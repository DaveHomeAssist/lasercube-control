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

// Patch a JSON API response in the browser. A request still in flight when its
// page closes (or its route is removed) must not crash the whole run with
// "Response has been disposed", so every step is guarded and falls back to
// letting the request through untouched.
async function patchJson(page, pattern, mutate) {
  await page.route(pattern, async route => {
    try {
      const res = await route.fetch();
      const j = await res.json();
      await route.fulfill({ response: res, json: mutate(j) || j });
    } catch (e) {
      await route.continue().catch(() => {});
    }
  });
}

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
    env: { ...process.env, RUST_LOG: 'warn', LL_PREVIOUS: JSON.stringify({exit:70,unix_time:1797778800,recent_event_labels:['Blind on:']}) },
  });
  let exitCode = 1;
  let serverExited = false;
  server.on('exit', code => { serverExited = true; if (code) console.error(`server exited with ${code}`); });
  // Never leave the simulator running on the test ports, even if a stray
  // promise rejection ends the run early.
  process.on('exit', () => { if (!serverExited) server.kill('SIGINT'); });
  process.on('unhandledRejection', e => {
    check('No unhandled promise rejection', false, String(e && e.message || e));
  });
  const launchOpts = process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {};
  const browser = await chromium.launch(launchOpts);
  try {
    await sleep(600);
    if (serverExited) throw new Error(`server did not start on port ${PORT} (port in use?)`);
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page.goto(BASE);
    await page.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);

    // ---- Honesty: simulator header, colour-balance floor badge, OSC bind failure ----
    {
      const unit = await page.evaluate(() => [
        document.getElementById('unitLine1').textContent, document.getElementById('unitLine2').textContent,
      ].join(' / '));
      check('Header says SIMULATOR, not the unit serial/firmware', /simulator/i.test(unit) && !/LC207200086|FW 3\.7/.test(unit), unit);

      const badgeHidden = () => page.evaluate(() => document.getElementById('floorBadge').hidden);
      check('Colour-floor badge hidden at default balance', await badgeHidden());
      const cfg0 = (await state(page)).safety;
      const withFloor = JSON.parse(JSON.stringify(cfg0));
      withFloor.color_balance.b.min = 0.12;
      await api(page, 'POST', '/api/config', { safety: withFloor });
      await page.waitForFunction(() => !document.getElementById('floorBadge').hidden, null, { timeout: 3000 }).catch(() => {});
      const badge = await page.evaluate(() => ({ hidden: document.getElementById('floorBadge').hidden, text: document.getElementById('floorBadge').textContent }));
      check('Colour-floor badge shows when a min floor is above 0 and says the dimmer caps it', !badge.hidden && /B 12%/.test(badge.text) && /capped by dimmer/i.test(badge.text) && !/not a hard cap/i.test(badge.text), badge.text);
      check('No amber FLOOR pill in the header (D2: the dimmer is a hard cap)', await page.evaluate(() => !document.getElementById('floorPill')));
      await api(page, 'POST', '/api/config', { safety: cfg0 });
      await page.waitForFunction(() => document.getElementById('floorBadge').hidden, null, { timeout: 3000 }).catch(() => {});
      check('Colour-floor badge clears when the floor returns to 0', await badgeHidden());

      // ---- T83: amber FLICKER pill follows /api/state.flicker_warn ----
      {
        const pps0 = (await state(page)).pps;
        const pill = () => page.evaluate(() => ({ hidden: document.getElementById('flickerPill').hidden, cls: document.getElementById('flickerPill').className }));
        check('FLICKER pill hidden at 25 kpps', (await pill()).hidden && !(await state(page)).flicker_warn);
        await api(page, 'POST', '/api/config', { pps: 1000 });
        await page.waitForFunction(() => !document.getElementById('flickerPill').hidden, null, { timeout: 3000 }).catch(() => {});
        const p1 = await pill(); const s1 = await state(page);
        check('FLICKER pill shows (amber) when est_fps < 20 Hz', !p1.hidden && s1.flicker_warn && /pill-flicker/.test(p1.cls), `est_fps=${s1.est_fps} pps=${s1.pps}`);
        await api(page, 'POST', '/api/config', { pps: pps0 });
        await page.waitForFunction(() => document.getElementById('flickerPill').hidden, null, { timeout: 3000 }).catch(() => {});
        check('FLICKER pill clears when pps returns', (await pill()).hidden);
      }

      const oscOk = await page.evaluate(() => document.getElementById('oscStat').textContent);
      check('OSC cell shows the port when listening', oscOk.startsWith(String(OSC_PORT)), oscOk);

      // A second engine whose OSC port is already taken must say so in the strip.
      const dgram = require('dgram');
      const blocker = dgram.createSocket('udp4');
      const P2 = PORT + 1, OSC2 = OSC_PORT + 1;
      await new Promise((res, rej) => blocker.bind(OSC2, '127.0.0.1', res).on('error', rej));
      const srv2 = spawn(BIN, ['serve', '--port', String(P2), '--osc-port', String(OSC2)], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
      try {
        await sleep(700);
        const p2 = await browser.newPage({ viewport: { width: 1440, height: 900 } });
        await p2.goto(`http://127.0.0.1:${P2}`);
        await p2.waitForFunction(() => /bind fail/i.test(document.getElementById('oscStat').textContent), null, { timeout: 3000 }).catch(() => {});
        const o = await p2.evaluate(() => {
          const b = document.getElementById('oscStat');
          return { text: b.textContent, warn: b.parentElement.classList.contains('warn'), title: b.parentElement.parentElement.title };
        });
        check('OSC bind failure shows in the telemetry strip', /bind fail/i.test(o.text) && o.warn && /failed to bind/.test(o.title), `${o.text} · ${o.title}`);
        await p2.close();
      } finally {
        srv2.kill('SIGINT');
        blocker.close();
      }
    }

    // ---- T19: ILDA test pattern cue renders in the simulator ----
    {
      const pad = await page.$('#cue-11');
      check('Cue pad 11 is the ILDA Test pattern', !!pad && /ILDA Test/i.test(await pad.textContent()));
      if (pad) await pad.click();
      let s = await waitFor(page, s => s.active_cue === 11 && s.pattern === 'ilda_test');
      check('ILDA Test cue selects ilda_test', s.active_cue === 11 && s.pattern === 'ilda_test', `pattern=${s.pattern} cue=${s.active_cue}`);
      s = await goLive(page);
      s = await waitFor(page, s => s.output_state === 'laser_on' && s.preview.some(p => p.lit), 2000);
      const lit = s.preview.filter(p => p.lit);
      const maxAbs = Math.max(...lit.map(p => Math.max(Math.abs(p.x), Math.abs(p.y))));
      check('ILDA Test frame is lit, within budget and inside +/-0.45', lit.length > 150 && s.point_count <= 500 && maxAbs <= 0.4501,
        `points=${s.point_count} lit=${lit.length} max|xy|=${maxAbs.toFixed(3)}`);
      await api(page, 'POST', '/api/blackout');
      await api(page, 'POST', '/api/cue', { id: 1 });
    }

    // Blind Apply must not block the heartbeat or issue an implicit re-arm.
    {
      await goLive(page);
      let dialogs = 0;
      const dismiss = dialog => { dialogs++; return dialog.dismiss(); };
      const transitions = [];
      const track = req => {
        const path = new URL(req.url()).pathname;
        if (['/api/arm_step', '/api/laser_on', '/api/blackout'].includes(path)) transitions.push(path);
      };
      page.on('dialog', dismiss);
      page.on('request', track);
      await page.click('#btnBlind');
      await page.waitForSelector('#btnBlind[aria-pressed="true"]');
      await page.click('#cue-4');
      await page.waitForSelector('#btnBlindApply');
      const staged = await state(page);
      check('Blind keeps the original cue live', staged.active_cue === 1 && staged.output_state === 'laser_on');
      await page.click('#btnBlindApply');
      const live = await waitFor(page, s => !s.blind && s.active_cue === 4);
      if (process.env.RC2_ACCEPTANCE) {
        const assert = require('node:assert/strict');
        assert.equal(live.allow_usb, false);
        assert.equal(live.mode, 'simulator');
        for (let n = 0; n < 20; n++) {
          const id = n % 2 ? 4 : 1;
          await page.waitForSelector('body[data-blind="off"]');
          const entered = page.waitForResponse(r => r.url() === BASE + '/api/blind' && r.request().method() === 'POST');
          await page.click('#btnBlind');
          assert.ok((await (await entered).json()).blind, 'enter failed at '+n);
          await page.waitForSelector('body[data-blind="on"]');
          const stagedResponse = page.waitForResponse(r => r.url() === BASE + '/api/cue' && r.request().method() === 'POST');
          await page.click('#cue-' + id);
          assert.ok((await (await stagedResponse).json()).blind?.edits, 'no staged cue at '+n);
          await page.waitForSelector('#blindBar:not([hidden]) #btnBlindApply:enabled');
          if (!n) await sleep(30000);
          const before = await state(page);
          assert.equal(before.output_state,'laser_on');
          assert.notEqual(before.active_cue,id);
          await page.click('#btnBlindApply');
          const after = await waitFor(page, s => !s.blind && s.active_cue === id);
          assert.equal(after.active_cue,id);
          assert.equal(after.output_state,'laser_on');
        }
        await page.waitForSelector('body[data-blind="off"]');
        await page.click('#btnBlind');
        await page.waitForSelector('body[data-blind="on"]');
        await page.click('#cue-1');
        await page.click('#btnBlindDiscard');
        await page.waitForSelector('body[data-blind="off"]');
        assert.equal((await state(page)).active_cue,4);
        check('20 uninterrupted Blind transitions including 30s staging', !dialogs && !transitions.length);
        await page.click('#btnDiag');
        await page.click('#reportForm summary');
        assert.match(await page.innerText('#previousExit'), /70/);
        const note = 'Cue → next look 🎵';
        await page.fill('#reportNote',note);
        await page.click('#reportReview');
        const reviewed = await page.textContent('#reportPreview');
        const current = JSON.parse(reviewed);
        assert.equal(current.description,note);
        assert.equal(current.evidence.output,'laser_on');
        assert.ok(current.evidence.recent_event_labels.some(e => e.action === 'Blind applied:'));
        const download = page.waitForEvent('download');
        await page.click('#reportSave');
        const zip = await (await download).path();
        const unpacked = require('child_process').execFileSync('unzip',['-p',zip,'report.json'],{encoding:'utf8'});
        assert.equal(unpacked,reviewed);
        await page.evaluate(async () => {
          const dt = new DataTransfer();
          const canvas = document.createElement('canvas');
          const blob = await new Promise(resolve => canvas.toBlob(resolve));
          dt.items.add(new File([blob], 'private.png', {type:'image/png'}));
          document.querySelector('#reportNote').dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt}));
        });
        await page.waitForSelector('#reportImage:visible');
        await page.click('#reportReview');
        const imageDownload = page.waitForEvent('download');
        await page.click('#reportSave');
        const imageZip = await (await imageDownload).path();
        const entries = require('child_process').execFileSync('unzip',['-Z1',imageZip],{encoding:'utf8'});
        assert.deepEqual(entries.trim().split('\n'),['report.json','screenshot.png']);
        require('child_process').execFileSync('unzip',['-t',imageZip]);
        await page.click('#reportRemove');
        assert.ok(await page.isHidden('#reportSave'));
        await page.selectOption('#reportWhen','previous');
        assert.ok(await page.isHidden('#reportSave'));
        await page.uncheck('#reportEvents');
        await page.click('#reportReview');
        const previous = JSON.parse(await page.textContent('#reportPreview'));
        assert.equal(previous.evidence.exit,70);
        assert.ok(!('recent_event_labels' in previous.evidence));
        await page.click('#reportCancel');
        assert.equal(await page.inputValue('#reportNote'),'');
        await page.click('#btnDiagClose');
        assert.equal((await state(page)).output_state,'laser_on');
        check('Local ZIP matches reviewed Unicode report, previous exit and cancellation work while live',true);
      }
      page.off('request', track);
      page.off('dialog', dismiss);
      check('Blind Apply changes the live cue without a dialog or re-arm',
        !live.blind && live.active_cue === 4 && live.output_state === 'laser_on' &&
        dialogs === 0 && transitions.length === 0);

      await page.click('#btnBlind');
      await page.waitForSelector('#btnBlind[aria-pressed="true"]');
      await page.click('#cue-1');
      await page.waitForSelector('#btnBlindApply');
      await api(page, 'POST', '/api/blackout');
      await page.click('#btnBlindApply');
      const dark = await waitFor(page, s => !s.blind && s.active_cue === 1);
      check('Blind Apply after blackout stays disarmed',
        !dark.blind && dark.active_cue === 1 && dark.output_state === 'disarmed');
    }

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

    // ---- Gap 6: .ild / .svg clip player in Show mode ----
    {
      const svg = n => Buffer.from(`<svg><path d="M ${n} 0 L ${n + 40} 80 L 0 80 Z" stroke="#00${n.toString(16).padStart(2, '0')}ff"/></svg>`);
      await page.setInputFiles('#clipFiles', [
        { name: 'seq_10.svg', mimeType: 'image/svg+xml', buffer: svg(10) },
        { name: 'seq_2.svg', mimeType: 'image/svg+xml', buffer: svg(2) },
        { name: 'seq_1.svg', mimeType: 'image/svg+xml', buffer: svg(1) },
      ]);
      let s = await waitFor(page, s => s.clip && s.clip.frames === 3);
      check('Numbered .svg sequence loads as 3 frames', !!s.clip && s.clip.frames === 3,
        s.clip ? `${s.clip.name}, ${s.clip.max_points} pts max` : String(s.last_event));
      // T51: the button follows the UI's next state poll, so wait for that render.
      await page.click('#tabClips');
      await page.waitForFunction(() => !document.getElementById('btnClipPlay').disabled, null, { timeout: 3000 }).catch(() => {});
      check('Play Clip enabled once loaded', !(await page.isDisabled('#btnClipPlay')));
      await page.click('#btnClipPlay');
      s = await waitFor(page, s => s.pattern === 'clip');
      check('Play Clip selects the Clip Player cue', s.pattern === 'clip' && s.active_cue === 10, `pattern=${s.pattern} cue=${s.active_cue}`);
      await page.evaluate(() => { const el = document.getElementById('clipFps'); el.value = '5'; el.dispatchEvent(new Event('input')); });
      await waitFor(page, s => s.clip.fps === 5);
      const seen = new Set();
      const t0 = Date.now();
      while (Date.now() - t0 < 1500) { seen.add((await state(page)).clip_frame); await sleep(40); }
      check('Sequence advances through all frames at 5 fps', seen.size === 3, `frames seen ${[...seen].sort().join(',')}`);
      await goLive(page);
      s = await waitFor(page, s => s.output_state === 'laser_on' && s.preview.some(p => p.lit), 2000);
      check('Clip frames reach the post-filter preview while LASER ON', s.preview.some(p => p.lit) && s.point_count > 50,
        `${s.preview.filter(p => p.lit).length} lit of ${s.point_count} state=${s.output_state}`);
      await api(page, 'POST', '/api/blackout');

      // ILDA: a 2-frame Format 5 file.
      const ild = [];
      const hdr = (n, fi) => { const b = Buffer.alloc(32); b.write('ILDA', 0); b[7] = 5; b.write('DEMO', 8); b.writeUInt16BE(n, 24); b.writeUInt16BE(fi, 26); b.writeUInt16BE(2, 28); return b; };
      for (const fi of [0, 1]) {
        ild.push(hdr(40, fi));
        for (let i = 0; i < 40; i++) {
          const p = Buffer.alloc(8);
          p.writeInt16BE(Math.round(Math.cos(i / 40 * 6.283) * 12000 * (fi + 1)), 0);
          p.writeInt16BE(Math.round(Math.sin(i / 40 * 6.283) * 12000 * (fi + 1)), 2);
          p[4] = 0; p[5] = 255; p[6] = 0; p[7] = 0;
          ild.push(p);
        }
      }
      ild.push(hdr(0, 0));
      await page.setInputFiles('#clipFiles', [{ name: 'demo.ild', mimeType: 'application/octet-stream', buffer: Buffer.concat(ild) }]);
      s = await waitFor(page, s => s.clip && s.clip.name.startsWith('demo.ild'));
      check('.ild file loads all frames', !!s.clip && s.clip.frames === 2 && s.clip.max_points === 40, s.clip ? s.clip.name : String(s.last_event));
      await page.setInputFiles('#clipFiles', [{ name: 'bad.ild', mimeType: 'application/octet-stream', buffer: Buffer.from('nope') }]);
      await sleep(300);
      s = await state(page);
      const info = await page.textContent('#clipInfo');
      check('Bad .ild is rejected and the last clip stays loaded', s.clip && s.clip.name.startsWith('demo.ild') && /rejected/i.test(s.last_event || ''), `${s.last_event}`);

      // OSC /lasercube/cue/10 plays the clip like the pad.
      await api(page, 'POST', '/api/cue', { id: 1 });
      const dgram = require('dgram');
      const pad = str => { const b = Buffer.from(str + '\0'); return Buffer.concat([b, Buffer.alloc((4 - b.length % 4) % 4)]); };
      const sock = dgram.createSocket('udp4');
      await new Promise(r => sock.send(Buffer.concat([pad('/lasercube/cue/10'), pad(',')]), OSC_PORT, '127.0.0.1', r));
      sock.close();
      s = await waitFor(page, s => s.active_cue === 10, 1000);
      check('OSC /lasercube/cue/10 plays the clip', s.active_cue === 10 && s.pattern === 'clip', `cue=${s.active_cue}`);
      void info;
    }

    // ---- E-stop latch: manual check at ARM without a camera, banner with one ----
    // The simulator never runs USB, so these responses are patched in the browser:
    // /api/state claims USB mode, /api/live claims a latched cube.
    {
      let camFresh = false;
      const p2 = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      await patchJson(p2, '**/api/state', j => {
        j.allow_usb = true;
        j.usb = { ...j.usb, connected: true };
        j.live = { ...j.live, usb_allowed: true, cam: camFresh ? { verdict: 'DARK', detail: '', peak: 0, ts: '', age_s: 0.5, stale: false } : undefined };
      });
      await patchJson(p2, '**/api/live', j => {
        Object.assign(j, { usb_allowed: true, usb_connected: true, latched: true,
          verdict: 'No light on camera: press the green RESET button once (after the white light flashes twice)' });
      });
      await p2.goto(BASE);
      await p2.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);
      await api(p2, 'POST', '/api/blackout');
      await sleep(300);
      await p2.click('#btnArm');
      await p2.waitForSelector('#estopDlg[open]', { timeout: 2000 }).catch(() => {});
      const dlgText = await p2.evaluate(() => { const d = document.getElementById('estopDlg'); return d.open ? d.textContent : ''; });
      check('No camera: ARM opens the E-stop check', /green RESET button\s+once/.test(dlgText) && /flash twice/.test(dlgText));
      await p2.click('#estopCancel');
      await sleep(200);
      let s = await state(p2);
      check('Cancel on the E-stop check keeps the console DISARMED', s.output_state === 'disarmed', s.output_state);
      await p2.click('#btnArm');
      await p2.waitForSelector('#estopDlg[open]', { timeout: 2000 });
      await p2.click('#estopOk');
      s = await waitFor(p2, s => s.output_state === 'armed', 1500);
      check('Done on the E-stop check ARMs', s.output_state === 'armed', s.output_state);
      await api(p2, 'POST', '/api/blackout');
      camFresh = true;
      await sleep(300);
      await p2.click('#btnArm');
      await sleep(300);
      const opened = await p2.evaluate(() => document.getElementById('estopDlg').open);
      s = await state(p2);
      check('Fresh camera: ARM skips the manual check', !opened && s.output_state === 'armed', `dialog=${opened} state=${s.output_state}`);
      await api(p2, 'POST', '/api/blackout');
      await p2.waitForFunction(() => document.getElementById('live').classList.contains('latched'), null, { timeout: 2000 }).catch(() => {});
      const banner = await p2.evaluate(() => ({ cls: document.getElementById('live').classList.contains('latched'), text: document.getElementById('lvVerdict').textContent }));
      check('Latched cube shows the press-green banner', banner.cls && /press the green RESET button once/.test(banner.text), banner.text);
      await p2.unrouteAll({ behavior: 'ignoreErrors' });
      await p2.close();
    }

    // ---- CAM tile (camera verdict from /api/live, stubbed) ----
    {
      let cam = null; // null = engine started without --camwatch-log
      await patchJson(page, '**/api/live', body => {
        if (cam) body.cam = cam; else delete body.cam;
      });
      await page.evaluate(() => { const d = document.getElementById('diagDrawer'); if (d && d.hidden) document.getElementById('btnDiag').click(); });
      const tile = () => page.evaluate(() => {
        const t = document.getElementById('camTile');
        const body = document.getElementById('diagBody');
        if (body) { body.scrollTop = 0; t.scrollIntoView({ block: 'center', inline: 'nearest' }); }
        document.documentElement.scrollTop = 0; document.body.scrollTop = 0;
        const r = t.getBoundingClientRect();
        return { text: document.getElementById('camStat').textContent, color: getComputedStyle(t.querySelector('.v')).color,
          bg: getComputedStyle(t).backgroundColor, visible: t.offsetParent !== null && r.height > 0 && r.top >= 0 && r.bottom <= innerHeight && r.right <= innerWidth };
      });
      const fresh = v => ({ verdict: v, detail: '', peak: v === 'DARK' ? 3 : 180, ts: new Date().toISOString(), age_s: 0.4, stale: false });
      const settle = () => sleep(700);
      const isRed = c => /rgb\(255, 31, 45\)|rgb\(196, 0, 15\)/.test(c);
      await api(page, 'POST', '/api/blackout');
      await settle();
      let u = await tile();
      check('CAM tile reads NO CAM without --camwatch-log', u.text === 'No cam' && u.visible, u.text);
      cam = fresh('LIGHT'); await settle(); u = await tile();
      check('CAM tile reads LIGHT', u.text === 'Light', u.text);
      cam = fresh('DARK'); await goLive(page); await settle(); u = await tile();
      check('CAM tile reads DARK with output ON, and is not red', u.text === 'Dark' && !isRed(u.color) && !isRed(u.bg), `${u.text} ${u.color}`);
      cam = { ...fresh('DARK'), stale: true, age_s: 9.2 }; await settle(); u = await tile();
      check('Stale camera reads NO CAM', u.text === 'No cam', u.text);
      cam = fresh('NO SIGNAL'); await settle(); u = await tile();
      check('Camera NO SIGNAL reads NO CAM', u.text === 'No cam', u.text);
      for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(200);
        const m = await page.evaluate(() => {
          const d = document.documentElement;
          const t = document.getElementById('camTile');
          const sc = document.getElementById('diagBody');
          if (sc && t) {
            const delta = t.getBoundingClientRect().top - sc.getBoundingClientRect().top;
            sc.scrollTop += delta - 12;
          }
          const r = t.getBoundingClientRect();
          return { scroll: d.scrollHeight > d.clientHeight || d.scrollWidth > d.clientWidth,
            inView: r.width > 0 && r.top >= 0 && r.bottom <= innerHeight && r.right <= innerWidth && r.left >= 0 };
        });
        check(`CAM tile visible with no page scroll at ${w}x${h}`, !m.scroll && m.inView, JSON.stringify(m));
        if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/cam-tile-${w}x${h}.png` });
      }
      await page.setViewportSize({ width: 1440, height: 900 });
      await api(page, 'POST', '/api/blackout');
      cam = null;
      await page.evaluate(() => { const d = document.getElementById('diagDrawer'); if (d && !d.hidden) document.getElementById('btnDiag').click(); });
      await page.unrouteAll({ behavior: 'ignoreErrors' });
    }

    // ---- T25: keep-out mask editor and scale/offset controls ----
    {
      await api(page, 'POST', '/api/blackout');
      await page.evaluate(() => { document.getElementById('maskDetails').open = true; document.getElementById('geoDetails').open = true; });
      await page.click('#btnMaskAdd');
      let s = await waitFor(page, s => (s.safety.keep_out_masks || []).length === 1, 1500);
      check('Add Mask creates a keep-out mask', (s.safety.keep_out_masks || []).length === 1, JSON.stringify(s.safety.keep_out_masks));
      await page.fill('#maskList input[data-i="0"][data-f="x_max"]', '0.4');
      await page.dispatchEvent('#maskList input[data-i="0"][data-f="x_max"]', 'change');
      await page.fill('#maskList input[data-i="0"][data-f="label"]', 'Door');
      await page.dispatchEvent('#maskList input[data-i="0"][data-f="label"]', 'change');
      s = await waitFor(page, s => s.safety.keep_out_masks[0] && s.safety.keep_out_masks[0].label === 'Door' && Math.abs(s.safety.keep_out_masks[0].x_max - 0.4) < 1e-3, 1500);
      const m0 = s.safety.keep_out_masks[0] || {};
      check('Editing a mask updates the engine', m0.label === 'Door' && Math.abs(m0.x_max - 0.4) < 1e-3, JSON.stringify(m0));
      await page.check('#camMask');
      s = await waitFor(page, s => s.safety.keep_out_masks.length === 2, 1500);
      check('Camera Keep-Out adds a preset alongside custom masks', s.safety.keep_out_masks.some(m => m.label === 'Camera') && s.safety.keep_out_masks.some(m => m.label === 'Door'), JSON.stringify(s.safety.keep_out_masks.map(m => m.label)));
      await page.uncheck('#camMask');
      await page.click('#maskList .mask-del[data-i="0"]');
      s = await waitFor(page, s => s.safety.keep_out_masks.length === 0, 1500);
      check('Removing masks empties keep_out_masks', s.safety.keep_out_masks.length === 0, JSON.stringify(s.safety.keep_out_masks));

      const span = s => s.preview.filter(p => p.lit).reduce((a, p) => Math.max(a, Math.abs(p.x)), 0);
      // Measure on a built-in cue: earlier sections leave the Clip Player (cue 10) active.
      await api(page, 'POST', '/api/cue', { id: 1 });
      await waitFor(page, s => s.active_cue === 1, 1500);
      s = await goLive(page);
      await sleep(200);
      const before = span(await state(page));
      await page.fill('#geoScaleX', '50');
      await page.dispatchEvent('#geoScaleX', 'change');
      await page.fill('#geoOffY', '0.2');
      await page.dispatchEvent('#geoOffY', 'change');
      s = await waitFor(page, s => Math.abs(s.safety.scale_x - 0.5) < 1e-3 && Math.abs(s.safety.offset_y - 0.2) < 1e-3, 1500);
      await sleep(200);
      const after = span(await state(page));
      check('Scale/offset controls reach the engine', Math.abs(s.safety.scale_x - 0.5) < 1e-3 && Math.abs(s.safety.offset_y - 0.2) < 1e-3, `scale_x=${s.safety.scale_x} offset_y=${s.safety.offset_y}`);
      check('Scale X 50% narrows the post-filter preview', after > 0 && after < before * 0.8, `max|x| ${before.toFixed(3)} -> ${after.toFixed(3)} · cue=${s.active_cue}`);
      await page.click('#btnGeoReset');
      s = await waitFor(page, s => s.safety.scale_x === 1 && s.safety.offset_y === 0, 1500);
      check('Reset Geometry restores 100% / 0', s.safety.scale_x === 1 && s.safety.offset_y === 0, `scale_x=${s.safety.scale_x} offset_y=${s.safety.offset_y}`);
      // T51: a stale field edit sent just before Reset (the browser's change-on-blur
      // when the button is clicked) must never land after the reset, even when the
      // network delivers it late. Delay that first POST on purpose.
      {
        let delayed = 0;
        await page.route('**/api/config', async route => {
          if (route.request().method() === 'POST' && delayed === 0) { delayed++; await sleep(400); }
          await route.continue();
        });
        await page.fill('#geoOffY', '0.3'); // focused, not committed yet
        await page.click('#btnGeoReset');   // blur sends 0.3 (held 400 ms), then the reset
        await sleep(1200);
        await page.unroute('**/api/config');
        const r = await state(page);
        const field = await page.inputValue('#geoOffY');
        check('Reset Geometry wins over a late stale offset POST', delayed === 1 && r.safety.offset_y === 0 && r.safety.scale_x === 1 && Number(field) === 0, `delayed=${delayed} offset_y=${r.safety.offset_y} scale_x=${r.safety.scale_x} field=${field}`);
      }

      // ---- T80: keystone wizard (drag corners on the preview, Reset) ----
      await page.check('#ksEdit');
      const box = await page.locator('#scope').boundingBox();
      const at = (x, y) => [box.x + (x + 1) / 2 * box.width, box.y + (1 - (y + 1) / 2) * box.height];
      const drag = async (from, to) => {
        await page.mouse.move(...at(...from)); await page.mouse.down();
        await page.mouse.move(...at(...to), { steps: 6 }); await page.mouse.up();
      };
      await drag([0.99, 0.99], [0.5, 0.5]);
      s = await waitFor(page, s => s.safety.keystone, 1500);
      const tr = s.safety.keystone && s.safety.keystone.tr;
      check('Keystone: dragging the TR handle sets the corner in the engine',
        tr && Math.abs(tr[0] - 0.5) < 0.03 && Math.abs(tr[1] - 0.5) < 0.03 && s.safety.keystone.bl[0] === -1, JSON.stringify(s.safety.keystone));
      check('Keystone readout shows the corners', (await page.textContent('#ksRead')).includes('TR 0.5'), await page.textContent('#ksRead'));
      await drag([0.5, 0.5], [-0.6, 0.6]);
      await page.waitForFunction(() => document.getElementById('ksRead').textContent.startsWith('refused'), null, { timeout: 1500 }).catch(() => {});
      s = await state(page);
      check('Keystone: a concave quad is refused by the engine (no warp)', s.safety.keystone === null && (await page.textContent('#ksRead')).startsWith('refused'), JSON.stringify(s.safety.keystone));
      await drag([0.99, 0.99], [0.7, 0.8]);
      await waitFor(page, s => s.safety.keystone, 1500);
      await page.click('#btnKsReset');
      s = await waitFor(page, s => s.safety.keystone === null, 1500);
      check('Reset Keystone clears to no warp', s.safety.keystone === null && (await page.textContent('#ksRead')).startsWith('off'));
      await page.uncheck('#ksEdit');
      await api(page, 'POST', '/api/blackout');
    }

    // ---- T20: colour balance presets ----
    {
      await page.evaluate(() => { document.getElementById('cbDetails').open = true; });
      await page.waitForFunction(() => document.querySelectorAll('#cbPreset option').length > 1, null, { timeout: 3000 });
      const opts = await page.$$eval('#cbPreset option', o => o.map(x => x.value));
      check('Colour presets load from /api/color_presets', opts.includes('default') && opts.includes('white_power'), opts.join(','));
      await api(page, 'POST', '/api/blackout');
      const dim0 = (await state(page)).safety.brightness_cap;
      await page.selectOption('#cbPreset', 'white_power');
      let s = await waitFor(page, s => Math.abs(s.safety.color_balance.g.max - 0.67) < 1e-3);
      const cb = s.safety.color_balance;
      check('White balance preset sends R 100% / G 67% / B 29%',
        cb.r.max === 1 && Math.abs(cb.g.max - 0.67) < 1e-3 && Math.abs(cb.b.max - 0.29) < 1e-3, JSON.stringify(cb));
      check('Picking a preset never arms or moves the dimmer', s.output_state === 'disarmed' && s.safety.brightness_cap === dim0,
        `${s.output_state} dimmer ${s.safety.brightness_cap}`);
      await page.fill('#cbRMax', '90');
      await page.dispatchEvent('#cbRMax', 'change');
      await page.locator('#dimmer').focus();
      await waitFor(page, s => Math.abs(s.safety.color_balance.r.max - 0.9) < 1e-3);
      await sleep(200);
      check('Editing a field shows Custom', (await page.inputValue('#cbPreset')) === '', await page.inputValue('#cbPreset'));
      await page.selectOption('#cbPreset', 'default');
      s = await waitFor(page, s => ['r', 'g', 'b'].every(k => s.safety.color_balance[k].max === 1 && s.safety.color_balance[k].gamma === 1 && s.safety.color_balance[k].min === 0));
      check('Default preset restores identity colour balance', ['r', 'g', 'b'].every(k => s.safety.color_balance[k].max === 1 && s.safety.color_balance[k].gamma === 1 && s.safety.color_balance[k].min === 0), JSON.stringify(s.safety.color_balance));
      await page.evaluate(() => { document.getElementById('cbDetails').open = false; });
    }

    // ---- T50: text contrast (WCAG AA) at the three sizes ----
    {
      const audit = () => {
        const parse = c => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1]; };
        const lum = ([r, g, b]) => { const f = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
        const over = (top, bot) => { const a = top[3]; return [0, 1, 2].map(i => top[i] * a + bot[i] * (1 - a)).concat(1); };
        const bgOf = el => { const stack = []; const er = el.getBoundingClientRect(); for (let a = el; a; a = a.parentElement) { const cs = getComputedStyle(a); const c = parse(cs.backgroundColor); if (c && c[3] > 0) { stack.push(c); if (c[3] >= 1) break; } const g = /^linear-gradient\((?:180deg, )?(rgba?\([^)]+\)), (rgba?\([^)]+\))\)$/.exec(cs.backgroundImage); if (g) { /* vertical two-stop gradient (BLACKOUT): sample it at the text's height */ const ar = a.getBoundingClientRect(); const t = Math.min(1, Math.max(0, (er.top + er.height / 2 - ar.top) / ar.height)); const c1 = parse(g[1]), c2 = parse(g[2]); const m = [0, 1, 2, 3].map(i => c1[i] + (c2[i] - c1[i]) * t); stack.push(m); if (m[3] >= 1) break; } } let base = [5, 7, 10, 1]; for (let i = stack.length - 1; i >= 0; i--) base = over(stack[i], base); return base; };
        const out = []; const seen = new Set();
        const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        while (w.nextNode()) {
          const t = w.currentNode; if (!t.textContent.trim()) continue;
          const el = t.parentElement; if (seen.has(el)) continue; seen.add(el);
          const cs = getComputedStyle(el); const r = el.getBoundingClientRect();
          if (!r.width || cs.visibility === 'hidden' || +cs.opacity === 0 || r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth) continue;
          if (el.closest('[aria-hidden="true"], .visually-hidden, [hidden]')) continue;
          let op = 1; for (let a = el; a; a = a.parentElement) op *= +getComputedStyle(a).opacity;
          if (el.closest('[disabled]') || el.closest('[aria-disabled="true"]')) continue; // disabled controls are exempt
          const bg = bgOf(el); let fg = parse(cs.color); fg = over([fg[0], fg[1], fg[2], fg[3] * op], bg);
          const L1 = lum(fg), L2 = lum(bg); const ratio = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05);
          const size = parseFloat(cs.fontSize), bold = +cs.fontWeight >= 700; const large = size >= 24 || (bold && size >= 18.66);
          const need = large ? 3 : 4.5;
          if (ratio < need) out.push({ el: (el.id ? '#' + el.id : el.tagName.toLowerCase() + '.' + [...el.classList].join('.')), text: t.textContent.trim().slice(0, 28), color: cs.color, ratio: +ratio.toFixed(2), need, size });
        }
        return out;
      };
      await page.evaluate(() => document.querySelectorAll('details').forEach(d => d.open = true));
      for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(250);
        const bad = await page.evaluate(audit);
        check(`All visible text meets WCAG AA contrast at ${w}x${h}`, bad.length === 0,
          bad.length ? `${bad.length}: ` + bad.slice(0, 4).map(x => `${x.el} "${x.text}" ${x.ratio}<${x.need}`).join('; ') : 'none below AA');
      }
      // ---- T61: light theme toggle ----
      const theme = () => page.evaluate(() => {
        const parse = c => { const m = String(c).match(/rgba?\(([^)]+)\)/); if (!m) return null; return m[1].split(/[ ,/]+/).filter(Boolean).map(Number); };
        const bo = getComputedStyle(document.getElementById('btnBlackout')).backgroundColor;
        const rgb = parse(bo);
        return {
          t: document.documentElement.dataset.avTheme || 'dark',
          pressed: document.getElementById('btnTheme').getAttribute('aria-pressed'),
          header: getComputedStyle(document.querySelector('header.status')).backgroundColor,
          stage: getComputedStyle(document.querySelector('.frame')).backgroundColor,
          blackout: bo,
          danger: !!(rgb && rgb[0] > rgb[1] + 20 && rgb[0] > rgb[2] + 20),
        };
      });
      const t0 = await theme();
      check('Console starts in the dark theme', t0.t === 'dark' && t0.pressed === 'false', JSON.stringify(t0.t));
      await page.click('#btnTheme');
      await sleep(200);
      const t1 = await theme();
      check('Theme button switches to light; preview stays dark; BLACKOUT stays red',
        t1.t === 'light' && t1.pressed === 'true' && t1.header !== t0.header && t1.stage === t0.stage && t0.danger && t1.danger, `${t1.t} stage ${t1.stage} blackout ${t1.blackout}`);
      await page.reload();
      await page.waitForSelector('#btnTheme');
      await sleep(600);
      check('Light theme is remembered across a reload', (await theme()).t === 'light');
      await page.evaluate(() => document.querySelectorAll('details').forEach(d => d.open = true));
      for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(250);
        const bad = await page.evaluate(audit);
        const scroll = await page.evaluate(() => { const d = document.documentElement; return d.scrollHeight > d.clientHeight || d.scrollWidth > d.clientWidth; });
        check(`Light theme: all text meets WCAG AA, no page scroll at ${w}x${h}`, bad.length === 0 && !scroll,
          bad.length ? `${bad.length}: ` + bad.slice(0, 4).map(x => `${x.el} "${x.text}" ${x.ratio}<${x.need}`).join('; ') : 'none below AA');
        if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/light-${w}x${h}.png` });
      }
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.click('#btnTheme');
      await sleep(200);
      check('Theme button switches back to dark', (await theme()).t === 'dark');
      await page.setViewportSize({ width: 1440, height: 900 });
    }

    // ---- T49: telemetry sparklines ----
    {
      await page.waitForTimeout(1600);
      const sp = await page.evaluate(() => ['sparkPts', 'sparkFps'].map(id => {
        const pl = document.querySelector(`#${id} polyline`).getAttribute('points').trim();
        const r = document.getElementById(id).getBoundingClientRect();
        const c = document.getElementById(id).parentElement.getBoundingClientRect();
        return { id, n: pl ? pl.split(' ').length : 0, h: Math.round(r.height), inCell: r.left >= c.left && r.right <= c.right + 0.5, stroke: getComputedStyle(document.querySelector(`#${id} polyline`)).stroke };
      }));
      check('Pts/Frame and FPS sparklines fill from the polled state, inside their cells', sp.every(x => x.n >= 2 && x.inCell), JSON.stringify(sp));
      check('Sparklines are not red', sp.every(x => !/rgb\(255, 31, 45\)/.test(x.stroke)), sp.map(x => x.stroke).join(' '));
    }

    // ---- Cube mode with no cube: no fake rates, ARM off, lock in the top bar ----
    {
      let paused = null;
      const p3 = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      await patchJson(p3, '**/api/state', j => {
        j.allow_usb = true;
        j.usb = { ...j.usb, connected: false };
        j.live = { ...j.live, usb_allowed: true, usb_connected: false };
      });
      await patchJson(p3, '**/api/live', j => { Object.assign(j, { usb_allowed: true, usb_connected: false, paused }); });
      await p3.goto(BASE);
      await api(p3, 'POST', '/api/blackout');
      await sleep(1200);
      const read = () => p3.evaluate(() => ({
        pps: document.getElementById('hudPps').textContent, fps: document.getElementById('hudFps').textContent,
        arm: document.getElementById('btnArm').disabled, armTitle: document.getElementById('btnArm').title,
        head: document.getElementById('stageMsgHead').textContent,
        lock: document.getElementById('tLock').textContent, lockTitle: document.getElementById('lockCell').title }));
      let r = await read();
      check('No cube linked: Output and Frame rate show a dash, not a rate', r.pps === '—' && r.fps === '—', `${r.pps} / ${r.fps}`);
      check('No cube linked: ARM is disabled and says why', r.arm && /no cube linked/i.test(r.armTitle) && /no cube linked/i.test(r.head), `${r.arm} ${r.head}`);
      await p3.evaluate(() => document.getElementById('btnArm').click());
      await sleep(300);
      check('No cube linked: clicking ARM does not arm', (await state(p3)).output_state === 'disarmed');
      check('Top bar shows the hardware lock as Clear in cube mode', r.lock === 'Clear', r.lock);
      paused = 'Hardware locked by DAVE at 2026-12-18 09:00:00Z: maintenance';
      await sleep(1200);
      r = await read();
      check('Top bar shows Locked with who/why when PAUSE.json is set', r.lock === 'Locked' && r.lockTitle.startsWith('Hardware locked by DAVE'), `${r.lock} · ${r.lockTitle.slice(0, 40)}`);
      await p3.close();
    }
    {
      check('Simulator: top bar Lock cell reads Sim', (await page.textContent('#tLock')) === 'Sim');
      const p4 = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      await patchJson(p4, '**/api/state', j => { j.watchdog_ok = false; j.heartbeat_age_ms = 1480; });
      await p4.goto(BASE);
      await sleep(1000);
      const w = await p4.evaluate(() => ({ t: document.getElementById('wdStat').textContent, title: document.getElementById('wdCell').title,
        cls: document.getElementById('wdCell').className }));
      check('Watchdog late shows the heartbeat age and a reason', w.t === 'Late 1.5 s' && /No UI heartbeat for 1480 ms \(limit \d+ ms\)/.test(w.title) && /warn/.test(w.cls), `${w.t} · ${w.cls} · ${w.title.slice(0, 50)}`);
      await p4.close();
      const c = await page.evaluate(() => {
        const pill = document.createElement('span'); pill.className = 'pill pill-on'; document.body.appendChild(pill);
        const on = getComputedStyle(pill).backgroundColor; pill.remove();
        return { on, off: getComputedStyle(document.getElementById('btnBlackout')).backgroundColor };
      });
      check('LASER ON colour is not the BLACKOUT red', c.on !== c.off, `${c.on} vs ${c.off}`);
    }

    // ---- T69/T195: hardware lock banner keeps ARM disabled ----
    {
      const reason = 'Hardware locked by DAVE at 2026-12-18 09:00:00Z: maintenance window, nothing runs on the cube until it is cleared';
      await api(page, 'POST', '/api/blackout');
      await patchJson(page, '**/api/live', j => { j.paused = reason; return j; });
      await sleep(1200);
      const p1 = await page.evaluate(() => ({ cls: document.getElementById('live').classList.contains('paused'),
        text: document.getElementById('lvVerdict').textContent, arm: document.getElementById('btnArm').disabled,
        head: document.getElementById('stageMsgHead').textContent, color: getComputedStyle(document.getElementById('lvVerdict')).color }));
      check('Hardware lock shows who/when/why in the live strip, in amber not red', p1.cls && p1.text.startsWith('Hardware locked by DAVE') && !/255, 31, 45/.test(p1.color), p1.text.slice(0, 40));
      check('Hardware lock keeps ARM disabled and the preview says Hardware locked', p1.arm && /hardware locked/i.test(p1.head), `arm disabled=${p1.arm} head=${p1.head}`);
      await page.evaluate(() => document.getElementById('btnArm').click());
      await sleep(400);
      check('Clicking ARM while locked does not arm', (await state(page)).output_state === 'disarmed');
      for (const [w, h] of [[1440, 900], [375, 812]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(300);
        const m = await page.evaluate(() => { const d = document.documentElement, b = document.getElementById('btnBlackout').getBoundingClientRect();
          return { scroll: d.scrollHeight > d.clientHeight || d.scrollWidth > d.clientWidth, blackout: b.bottom <= innerHeight && b.right <= innerWidth }; });
        check(`Lock banner fits with BLACKOUT on screen at ${w}x${h}`, !m.scroll && m.blackout, JSON.stringify(m));
        if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/paused-${w}x${h}.png` });
      }
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.unroute('**/api/live');
      await sleep(1200);
      check('Clearing the lock re-enables ARM', !(await page.evaluate(() => document.getElementById('btnArm').disabled)));
    }

    // ---- T72: relatch note after a hard BLACKOUT ----
    {
      const note = 'Hard BLACKOUT sent SET_OUTPUT(0). A US cube may stay dark until the green RESET is pressed again.';
      await patchJson(page, '**/api/live', j => { j.relatch_risk = note; return j; });
      await sleep(1200);
      const r = await page.evaluate(() => ({ cls: document.getElementById('live').classList.contains('relatch'),
        text: document.getElementById('lvVerdict').textContent, color: getComputedStyle(document.getElementById('lvVerdict')).color,
        arm: document.getElementById('btnArm').disabled }));
      check('Relatch note shows in amber after a hard BLACKOUT and blocks nothing', r.cls && r.text.includes('green RESET') && !/255, 31, 45/.test(r.color) && !r.arm, r.text.slice(0, 50));
      await page.unroute('**/api/live');
      await sleep(1200);
      check('Relatch note clears when /api/live drops it', !(await page.evaluate(() => document.getElementById('live').classList.contains('relatch'))));
    }

    // ---- T73: Last session panel ----
    {
      const report = ['# Walkthrough report: test', '', '| Field | Value |', '|---|---|',
        '| Result | \u{1F534} STOPPED |', '| Reason | Nick answered NO at the E-stop check |', '| Duration | 42 s |', '',
        '## Stages', '', '| Stage | Start (UTC) | Pop-ups | LASER ON | Blackouts | Cam passed | Cam skipped | Problems | Status |',
        '|---|---|---|---|---|---|---|---|---|',
        '| PREFLIGHT | 15:00:00 | 6 | 0 | 0 | 0 | 0 | 0 | \u{1F7E2} |',
        '| FIRST LIGHT | 15:00:10 | 3 | 1 | 0 | 0 | 1 | 1 | \u{1F7E0} needed attention |',
        '| KILL SWITCHES | 15:00:20 | 2 | 0 | 1 | 0 | 0 | 0 | \u{1F534} stopped here |'].join('\n');
      await page.route('**/api/last_session', route => route.fulfill({ json: { folder: '2026-12-17-test-dry-sim-150000Z', modified_ms: Date.now(), report } }));
      await page.evaluate(() => loadLastSession());
      await sleep(300);
      await page.evaluate(() => { const d = document.getElementById('diagDrawer'); if (d) d.hidden = false; });
      const ls = await page.evaluate(() => ({ res: document.getElementById('lastResult').textContent,
        resColor: getComputedStyle(document.getElementById('lastResult')).color,
        rows: [...document.querySelectorAll('#lastStages tr')].map(r => [r.cells[0].textContent, r.cells[1].textContent, r.cells[1].className, getComputedStyle(r.cells[1]).color]) }));
      check('Last session shows the report result and every stage', ls.res === 'STOPPED' && ls.rows.length === 3 && ls.rows[0][1] === 'Pass' && ls.rows[2][1] === 'stopped here', JSON.stringify(ls.rows.map(r => r[0] + ':' + r[1])));
      check('Last session marks problems amber and passes calm, never red',
        ls.rows[0][2].includes('ok') && ls.rows[1][2].includes('bad') && ls.rows[2][2].includes('bad') && ![ls.resColor, ...ls.rows.map(r => r[3])].some(c => /255, 31, 45/.test(c)), ls.resColor);
      await page.route('**/api/last_session', route => route.fulfill({ json: null }));
      await page.evaluate(() => loadLastSession());
      await sleep(300);
      check('Last session reads "none yet" with no report', (await page.evaluate(() => document.getElementById('lastResult').textContent)) === 'None yet');
      await page.unroute('**/api/last_session');
    }

    // ---- T48: keyboard shortcuts help ----
    {
      const shown = () => page.evaluate(() => getComputedStyle(document.getElementById('keysHelp')).display !== 'none');
      await page.locator('#btnKeys').focus();
      await page.keyboard.press('Enter');
      check('Keys button opens the shortcuts list', await shown());
      await page.keyboard.press('Shift+Slash');
      check('? closes the shortcuts list', !(await shown()));
      await page.keyboard.press('Shift+Slash');
      check('? opens the shortcuts list', await shown());
      const s0 = await goLive(page);
      await page.keyboard.press('Escape');
      const s1 = await waitFor(page, s => s.output_state === 'disarmed', 1000);
      check('Esc blacks out with the shortcuts list open, and closes it',
        s0.output_state === 'laser_on' && s1.output_state === 'disarmed' && !(await shown()), `${s0.output_state} -> ${s1.output_state}`);
      await page.keyboard.press('Shift+Slash');
      for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(200);
        const m = await page.evaluate(() => {
          const d = document.documentElement, k = document.getElementById('keysHelp').getBoundingClientRect();
          const p = document.getElementById('btnBlackout').getBoundingClientRect();
          const hit = document.elementFromPoint(p.left + p.width / 2, p.top + p.height / 2);
          const b = document.getElementById('btnKeys').getBoundingClientRect();
          return { scroll: d.scrollHeight > d.clientHeight || d.scrollWidth > d.clientWidth || d.scrollLeft > 0 || d.scrollTop > 0 || document.body.scrollLeft > 0,
            inView: k.top >= 0 && k.bottom <= innerHeight && k.right <= innerWidth, panicOnTop: !!(hit && hit.closest('#btnBlackout')),
            btn: Math.round(b.width) + 'x' + Math.round(b.height), btnVisible: b.width > 0 && b.right <= innerWidth,
            pastEdge: [...document.querySelectorAll('body *')].filter(el => {
              const q = el.getBoundingClientRect();
              if (!q.width || q.right <= innerWidth + 1) return false;
              for (let a = el.parentElement; a; a = a.parentElement) if (/auto|scroll/.test(getComputedStyle(a).overflowX)) return false;
              return true;
            }).map(el => (el.id || el.className || el.tagName).toString().slice(0, 24) + ':' + Math.round(el.getBoundingClientRect().right)).slice(0, 6),
            blackoutRight: Math.round(p.right) };
        });
        check(`Shortcuts list fits, BLACKOUT stays on top, nothing past the right edge at ${w}x${h}`, !m.scroll && m.inView && m.panicOnTop && m.btnVisible && m.pastEdge.length === 0 && m.blackoutRight <= w, JSON.stringify(m));
        if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/keys-${w}x${h}.png` });
      }
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.keyboard.press('Shift+Slash');
    }

    // ---- Viewport lock (no page scroll) with the new controls ----
    for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
      await page.setViewportSize({ width: w, height: h });
      await sleep(200);
      const m = await page.evaluate(() => ({ sh: document.documentElement.scrollHeight, ch: document.documentElement.clientHeight, sw: document.documentElement.scrollWidth, cw: document.documentElement.clientWidth }));
      check(`No page scroll at ${w}x${h}`, m.sh <= m.ch && m.sw <= m.cw, JSON.stringify(m));
      if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/show-${w}x${h}.png` });
    }
    await page.setViewportSize({ width: 1440, height: 900 });

    // ---- Gap 2: framing is mandatory before Start Burn ----
    await page.click('#tabBurn');
    await waitFor(page, s => s.op_mode === 'burn');
    await page.click('#burnGate');
    let s = await waitFor(page, s => s.burn.gate_confirmed);
    check('Start Burn button disabled with gate on but no framing', await page.isDisabled('#btnBurnStart'));
    s = await api(page, 'POST', '/api/burn', { action: 'start' });
    check('API start refused without framing', s.burn.status === 'idle', `status=${s.burn.status} event="${s.last_event}"`);
    {
      const st = await state(page);
      const lbl = await page.textContent('#btnFramePrev');
      const byteTxt = await page.textContent('#burnFramingByte');
      const lvl = Math.round(st.burn.config.framing_power_cap * 100);
      check('Framing button shows the real level and the green byte',
        lbl === `Framing (${lvl}%)` && byteTxt.includes(`G ${st.framing_green_byte}/255`), `${lbl} | ${byteTxt}`);
    }
    await page.click('#btnFramePrev');
    await sleep(2500);
    s = await state(page);
    check('Framing while DISARMED does not unlock Start', !s.burn.framing_ready && await page.isDisabled('#btnBurnStart'),
      `framing_secs=${s.burn.framing_secs.toFixed(2)}`);
    await page.click('#btnArm');
    await page.click('#btnLaserOn');
    s = await waitFor(page, s => s.burn.framing_ready, 4000);
    await page.waitForFunction(() => !document.getElementById('btnBurnStart').disabled, null, { timeout: 1000 }).catch(() => {});
    check('Framing with LASER ON for 2 s unlocks Start', s.burn.framing_ready && !(await page.isDisabled('#btnBurnStart')),
      `framing_secs=${s.burn.framing_secs.toFixed(2)}`);

    // ---- Gap 5: multi-pass + cooldown advance and complete ----
    // A state poll can repaint the inputs between edits, so re-send until the engine agrees.
    for (let attempt = 0; attempt < 4; attempt++) {
      await page.evaluate(() => {
        const set = (id, v) => { const el = document.getElementById(id); el.value = String(v); el.dispatchEvent(new Event('input')); };
        set('burnSpd', 100); set('burnPasses', 2); set('burnCool', 1); set('burnMaxJob', 60);
      });
      s = await waitFor(page, s => s.burn.config.passes === 2 && s.burn.config.cooldown_secs === 0.5, 1000);
      if (s.burn.config.passes === 2 && s.burn.config.cooldown_secs === 0.5) break;
    }
    check('UI sends passes and cooldown', s.burn.config.passes === 2 && s.burn.config.cooldown_secs === 0.5,
      `passes=${s.burn.config.passes} cooldown=${s.burn.config.cooldown_secs}`);
    s = await waitFor(page, s => s.burn.framing_ready, 10000);
    // T51: the cooldown lasts 0.5 s, so polling /api/state can miss it on a busy
    // machine. Wait for the job to end, then read the engine's own burn events,
    // which record every pass transition in order.
    const evBefore = (await api(page, 'GET', '/api/events')).rev;
    await page.click('#btnBurnStart');
    const t0 = Date.now();
    s = await waitFor(page, s => ['completed', 'aborted'].includes(s.burn.status) || s.output_state !== 'laser_on', 20000);
    const burnEv = (await api(page, 'GET', `/api/events?since=${evBefore}`)).events
      .filter(e => e.kind === 'burn').map(e => e.message);
    const phases = burnEv.map(m => /^Burn job started \(pass 1\)/.test(m) ? 'running:1' : /complete, cooling down/.test(m) ? 'cooldown' : /^Pass (\d+)\/\d+ started/.test(m) ? `running:${m.match(/^Pass (\d+)/)[1]}` : /^Burn complete/.test(m) ? 'completed' : null).filter(Boolean);
    const want = ['running:1', 'cooldown', 'running:2', 'completed'];
    check('Passes run 1 -> cooldown -> 2 -> completed', s.burn.status === 'completed' && s.burn.current_pass === 2 && JSON.stringify(phases) === JSON.stringify(want),
      `${s.burn.status}:${s.burn.current_pass} · ${burnEv.join(' > ')} in ${((Date.now() - t0) / 1000).toFixed(1)} s`);
    // The UI polls every 50 ms, so give it a moment to render the final state.
    await page.waitForFunction(() => /completed/.test(document.getElementById('burnStatus').textContent), null, { timeout: 2000 }).catch(() => {});
    const label = await page.textContent('#burnStatus');
    check('Job status shows completed passes', /completed · 2\/2 passes/.test(label), label);

    // ---- Gap 3 (black box): watchdog under a slow, heavy burn ----
    await page.evaluate(() => {
      const set = (id, v) => { const el = document.getElementById(id); el.value = String(v); el.dispatchEvent(new Event('input')); };
      // T22: 0.05 units/s now really runs at 0.05 (was 0.25), so the default
      // SVG takes about 77 s a pass: raise the job limit to fit it.
      set('burnSpd', 5); set('burnPasses', 1); set('burnMaxJob', 120);
    });
    await waitFor(page, s => Math.abs(s.burn.config.speed_units_per_sec - 0.05) < 1e-6);
    // ---- T22: 0.02 units/s hard floor, SLOW band below 0.05 ----
    {
      let lbl = await page.textContent('#burnSpdVal');
      check('T22: 0.05 units/s is not flagged slow', lbl.trim() === '0.05', lbl);
      await page.evaluate(() => { const el = document.getElementById('burnSpd'); el.value = '3'; el.dispatchEvent(new Event('input')); });
      let st = await waitFor(page, s => Math.abs(s.burn.config.speed_units_per_sec - 0.03) < 1e-6);
      lbl = await page.textContent('#burnSpdVal');
      check('T22: 0.03 units/s shows SLOW and runs at 3 kpps', /0\.03 · SLOW/.test(lbl) && st.burn_speed.slow && st.burn_speed.job_pps === 3000,
        `${lbl} · job_pps=${st.burn_speed.job_pps}`);
      st = await api(page, 'POST', '/api/burn', { config: { ...st.burn.config, speed_units_per_sec: 0.001 } });
      check('T22: API request below the floor runs at 0.02 units/s, 2 kpps',
        Math.abs(st.burn.config.speed_units_per_sec - 0.02) < 1e-6 && st.burn_speed.job_pps === 2000 && Math.abs(st.burn_speed.planned - 0.02) < 1e-4,
        `speed=${st.burn.config.speed_units_per_sec} planned=${st.burn_speed.planned} pps=${st.burn_speed.job_pps}`);
      await page.evaluate(() => { const el = document.getElementById('burnSpd'); el.value = '5'; el.dispatchEvent(new Event('input')); });
      await waitFor(page, s => Math.abs(s.burn.config.speed_units_per_sec - 0.05) < 1e-6);
    }
    // Layout and blackout reachability on a separate simulator so this
    // page's burn job is left alone for the watchdog check below.
    {
      const VPORT = PORT + 3;
      const srvV = spawn(BIN, ['serve', '--port', String(VPORT), '--osc-port', String(OSC_PORT + 3)], {
        stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LL_PREVIOUS: JSON.stringify({exit:70,unix_time:1797778800,recent_event_labels:['Blind on:']}) },
      });
      await sleep(600);
      const vp = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      await vp.goto(`http://127.0.0.1:${VPORT}`);
      await vp.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);
      const auditType = () => vp.evaluate(() => {
        const tiny = [];
        const caps = [];
        const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        while (w.nextNode()) {
          const t = w.currentNode;
          const raw = t.textContent.replace(/\s+/g, ' ').trim();
          if (!raw) continue;
          const el = t.parentElement;
          if (!el || el.closest('[hidden], .visually-hidden, [aria-hidden="true"]')) continue;
          const cs = getComputedStyle(el);
          const r = el.getBoundingClientRect();
          if (!r.width || !r.height || cs.display === 'none' || cs.visibility === 'hidden' || +cs.opacity === 0) continue;
          if (r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth) continue;
          const size = parseFloat(cs.fontSize);
          if (size < 10.5) tiny.push({ size, text: raw.slice(0, 40) });
          const letters = raw.replace(/[^A-Za-z]/g, '');
          const upper = letters.length >= 8 && letters === letters.toUpperCase() && /\s/.test(raw);
          const meta = cs.textTransform === 'uppercase' && raw.length <= 24 && raw.split(' ').length <= 4;
          if (upper && !meta && !el.closest('.label, h3')) caps.push(raw.slice(0, 60));
        }
        return { tiny, caps };
      });
      const center = () => vp.evaluate(() => {
        const stage = document.querySelector('.stage').getBoundingClientRect();
        const x0 = stage.left + stage.width / 3, x1 = stage.left + 2 * stage.width / 3;
        const y0 = stage.top + stage.height / 3, y1 = stage.top + 2 * stage.height / 3;
        const hits = [];
        for (const el of document.querySelectorAll('.stage *')) {
          if (el.id === 'scope' || el.closest('canvas') || el.closest('.watermark') || el.classList.contains('frame')) continue;
          if (el.closest('[hidden]')) continue;
          const r = el.getBoundingClientRect();
          if (r.width < 8 || r.height < 8) continue;
          const cs = getComputedStyle(el);
          if (cs.display === 'none' || cs.visibility === 'hidden' || +cs.opacity === 0) continue;
          const ix = Math.min(r.right, x1) - Math.max(r.left, x0);
          const iy = Math.min(r.bottom, y1) - Math.max(r.top, y0);
          if (ix > 8 && iy > 8) hits.push((el.id || el.className || el.tagName).toString().slice(0, 40));
        }
        return hits.slice(0, 8);
      });
      for (const [w, h] of [[1440, 900], [1920, 1080]]) {
        await vp.setViewportSize({ width: w, height: h });
        await sleep(200);
        const type = await auditType();
        check(`No text under 11 px at ${w}x${h}`, type.tiny.length === 0, JSON.stringify(type.tiny.slice(0, 4)));
        check(`No all-caps sentences at ${w}x${h}`, type.caps.length === 0, type.caps.join(' | '));
        const hits = await center();
        check(`Nothing covers the stage center third at ${w}x${h}`, hits.length === 0, hits.join(' | '));
      }
      await vp.setViewportSize({ width: 1440, height: 900 });
      const blackoutFrom = async (label, how) => {
        await api(vp, 'POST', '/api/arm_step');
        await api(vp, 'POST', '/api/laser_on');
        const s0 = await waitFor(vp, s => s.output_state === 'laser_on');
        if (how === 'click') await vp.click('#btnBlackout');
        else if (how === 'space') { await vp.locator('body').click({ position: { x: 8, y: 8 } }); await vp.keyboard.press('Space'); }
        else await vp.keyboard.press('Escape');
        const s1 = await waitFor(vp, s => s.output_state === 'disarmed', 1500);
        check(`Blackout via ${label}`, s0.output_state === 'laser_on' && s1.output_state === 'disarmed', `${s0.output_state} -> ${s1.output_state}`);
      };
      await blackoutFrom('click', 'click');
      await blackoutFrom('Space', 'space');
      await blackoutFrom('Esc', 'esc');
      await api(vp, 'POST', '/api/mode', { op_mode: 'burn' });
      await blackoutFrom('Esc in Forge', 'esc');
      await api(vp, 'POST', '/api/mode', { op_mode: 'show' });
      await api(vp, 'POST', '/api/blind', { action: 'enter' });
      await blackoutFrom('Esc in Blind', 'esc');
      await api(vp, 'POST', '/api/blind', { action: 'discard' });
      await vp.click('#btnDiag');
      await blackoutFrom('click with Diagnostics open', 'click');
      const openHits = await center();
      check('Open Diagnostics stays out of the stage center third', openHits.length === 0, openHits.join(' | '));
      await vp.close();
      srvV.kill('SIGINT');
    }

    if ((await state(page)).output_state !== 'laser_on') {
      await api(page, 'POST', '/api/arm_step');
      await api(page, 'POST', '/api/laser_on');
      await waitFor(page, s => s.output_state === 'laser_on', 2000);
    }
    await api(page, 'POST', '/api/burn', { action: 'framing' });
    // T51: generous waits (not checks) so a busy machine still gets there.
    s = await waitFor(page, s => s.burn.framing_ready, 10000);
    await api(page, 'POST', '/api/burn', { action: 'start' });
    s = await waitFor(page, s => s.burn.status === 'running', 8000);
    check('Slow burn running', s.burn.status === 'running' && s.output_state === 'laser_on', `status=${s.burn.status} out=${s.output_state} points=${s.point_count} event=${s.last_event}`);
    // Kill the page's heartbeats, then read the watchdog's own blackout time
    // from the session log (a /api/state poll during a 385k-point burn is slow,
    // so its response time would overstate the disarm time).
    const probe = await browser.newPage();
    await probe.goto(BASE + '/api/state');
    const rev0 = (await api(probe, 'GET', '/api/events')).rev;
    await page.close();
    const tClose = Date.now();
    let ev = null;
    let seen = [];
    // T51: the timing comes from the event's own engine timestamp, so waiting
    // longer for a slow /api/events reply under a heavy burn does not loosen it.
    while (!ev && Date.now() - tClose < 10000) {
      const r = await api(probe, 'GET', `/api/events?since=${rev0}`);
      seen = r.events.map(e => e.message);
      ev = r.events.find(e => /Watchdog timeout/.test(e.message || ''));
      if (!ev) await sleep(50);
    }
    const st = (await state(probe)).output_state;
    const dt = ev ? ev.unix_ms - tClose : NaN;
    check('Watchdog disarms within 1.5 s of the last heartbeat during a heavy burn', st === 'disarmed' && dt <= 1550,
      ev ? `${dt} ms after the tab closed (last heartbeat was 0-250 ms earlier)` : `no watchdog event in 10 s; state=${st}; events: ${seen.join(' | ')}`);

    exitCode = results.every(r => r.ok) ? 0 : 1;
  } catch (e) {
    check('UI suite ran to completion', false, String(e));
    console.error(e);
  } finally {
    await browser.close();
    server.kill('SIGINT');
  }
  console.log(`\n${results.filter(r => r.ok).length}/${results.length} UI checks passed`);
  process.exit(exitCode);
})();

#!/usr/bin/env node
// Headless UI acceptance checks for the operator console (simulator only).
//
// Usage: cargo build && node scripts/ui_acceptance.js
// Starts `target/debug/lasercube-control serve` on spare ports (never --allow-usb),
// drives the UI with Playwright/Chromium and exits non-zero on any failure.
// Env: LC_PORT (default 28765), LC_OSC_PORT (default 29000), CHROMIUM_PATH (optional).

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { chromium } = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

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
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-ui-media-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_MEDIA_DIR: mediaDir },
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
      const srv2 = spawn(BIN, ['serve', '--port', String(P2), '--osc-port', String(OSC2), '--media-dir', path.join(mediaDir, 'second')], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
      try {
        await sleep(700);
        const p2 = await browser.newPage({ viewport: { width: 1440, height: 900 } });
        await p2.goto(`http://127.0.0.1:${P2}`);
        await p2.waitForFunction(() => /bind fail/i.test(document.getElementById('oscStat').textContent), null, { timeout: 3000 }).catch(() => {});
        await p2.waitForFunction(() => !document.getElementById('hdrFault').hidden, null, { timeout: 3000 }).catch(() => {});
        const o = await p2.evaluate(() => {
          const b = document.getElementById('oscStat');
          const c = document.getElementById('oscCell');
          return { text: b.textContent, warn: c.classList.contains('fault'), title: c.title, line: document.getElementById('hdrFault').hidden ? '' : document.getElementById('hdrFault').textContent };
        });
        check('OSC bind failure shows on its page and in the header', /bind fail/i.test(o.text) && o.warn && /failed to bind/.test(o.title) && /^OSC: /.test(o.line), `${o.text} · ${o.title} · ${o.line}`);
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
      await api(page, 'POST', '/api/disarm');
      await api(page, 'POST', '/api/cue', { id: 1 });
    }

    // ---- Gap 1: Esc blacks out from every focus, including the Burn SVG textarea ----
    await api(page, 'POST', '/api/mode', { op_mode: 'burn' });
    await sleep(150);
    for (const [label, sel] of [
      ['Burn SVG textarea', '#burnSvg'],
      ['speed slider', '#burnSpd'],
      ['spectrum list', '#burnSpec + button.pick'],
      ['Forge mode button', '#modeForge'],
    ]) {
      const s0 = await goLive(page);
      await page.focus(sel);
      const t0 = Date.now();
      await page.keyboard.press('Escape');
      const s1 = await waitFor(page, s => s.output_state === 'armed', 1000);
      check(`Esc blacks out with ${label} focused`, s0.output_state === 'laser_on' && s1.output_state === 'armed',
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
      const s2 = await waitFor(page, s => s.output_state === 'armed', 1000);
      check('Space blacks out with a slider focused', s2.output_state === 'armed');
    }
    await api(page, 'POST', '/api/mode', { op_mode: 'show' });

    // ---- Gap 6: .ild / .svg clip player in Show mode ----
    {
      await page.click('#tabClips');
      await page.waitForSelector('#mediaEmpty:not([hidden])', { timeout: 5000 }).catch(() => {});
      check('Empty library says so and offers no item controls',
        await page.isHidden('#mediaSelected') && /No media yet/.test(await page.textContent('#mediaEmpty')));
      const svg = n => Buffer.from(`<svg><path d="M ${n} 0 L ${n + 40} 80 L 0 80 Z" stroke="#00${n.toString(16).padStart(2, '0')}ff"/></svg>`);
      await page.setInputFiles('#clipFiles', [
        { name: 'seq_10.svg', mimeType: 'image/svg+xml', buffer: svg(10) },
        { name: 'seq_2.svg', mimeType: 'image/svg+xml', buffer: svg(2) },
        { name: 'seq_1.svg', mimeType: 'image/svg+xml', buffer: svg(1) },
      ]);
      await page.waitForSelector('#mediaSelected:not([hidden])', { timeout: 5000 }).catch(() => {});
      const lib = await api(page, 'GET', '/api/media');
      let s = await state(page);
      check('Numbered .svg sequence imports as one 3-frame item', lib.items.length === 1 && lib.items[0].frames === 3 && lib.items[0].kind === 'SvgSeq',
        lib.items.map(i => `${i.name} ${i.frames} fr`).join(', '));
      check('Import only adds to the library: no pad or output changes', !s.clip && !(s.media && s.media.playing) && s.pattern !== 'clip');
      await page.click('#btnClipPlay');
      s = await waitFor(page, s => s.pattern === 'clip');
      check('Play selects the Clip Player cue', s.pattern === 'clip' && s.active_cue === 10, `pattern=${s.pattern} cue=${s.active_cue}`);
      await page.evaluate(() => { const el = document.getElementById('clipFps'); el.value = '5'; el.dispatchEvent(new Event('input')); });
      await waitFor(page, s => s.clip.fps === 5);
      const seen = new Set();
      const t0 = Date.now();
      while (Date.now() - t0 < 1500) { seen.add((await state(page)).clip_frame); await sleep(40); }
      check('Sequence advances through all frames at 5 fps', seen.size === 3, `frames seen ${[...seen].sort().join(',')}`);
      // T200: the Playback select is wired (was a disabled Loop checkbox).
      await page.selectOption('#clipPlayback', 'once', { force: true });
      s = await waitFor(page, s => s.clip && s.clip.playback === 'once', 3000);
      check('Switching a looping clip to Once restarts rather than blanking',
        s.clip.playback === 'once' && s.clip_done === false,
        `playback=${s.clip.playback} done=${s.clip_done} frame=${s.clip_frame}`);
      s = await waitFor(page, s => s.clip.playback === 'once' && s.clip_done, 3000);
      check('Playback Once finishes and goes blank', s.clip.playback === 'once' && s.clip_done === true,
        `playback=${s.clip.playback} done=${s.clip_done} info=${await page.textContent('#clipInfo')}`);
      await page.selectOption('#clipPlayback', 'loop', { force: true });
      s = await waitFor(page, s => s.clip.playback === 'loop' && !s.clip_done, 3000);
      check('Playback Loop restarts the sequence', s.clip.playback === 'loop' && s.clip_done === false, `playback=${s.clip.playback}`);
      await goLive(page);
      s = await waitFor(page, s => s.output_state === 'laser_on' && s.preview.some(p => p.lit), 2000);
      check('Clip frames reach the post-filter preview while LASER ON', s.preview.some(p => p.lit) && s.point_count > 50,
        `${s.preview.filter(p => p.lit).length} lit of ${s.point_count} state=${s.output_state}`);
      await api(page, 'POST', '/api/disarm');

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
      await page.waitForFunction(() => /demo/.test(document.getElementById('clipInfo').textContent), null, { timeout: 5000 }).catch(() => {});
      const ildItem = (await api(page, 'GET', '/api/media')).items.find(i => i.kind === 'Ild');
      check('.ild file imports all frames', !!ildItem && ildItem.frames === 2 && ildItem.max_points === 40, ildItem ? ildItem.name : 'missing');
      await page.setInputFiles('#clipFiles', [{ name: 'bad.ild', mimeType: 'application/octet-stream', buffer: Buffer.from('nope') }]);
      await page.waitForFunction(() => document.getElementById('mediaNote').dataset.bad === '1', null, { timeout: 5000 }).catch(() => {});
      const said = await page.textContent('#mediaNote');
      check('Bad .ild is refused with a message and nothing is lost', /bad\.ild/.test(said) && (await api(page, 'GET', '/api/media')).items.length === 2, said);

      // OSC /lasercube/cue/10 plays the clip like the pad.
      await api(page, 'POST', '/api/cue', { id: 1 });
      const dgram = require('dgram');
      const pad = str => { const b = Buffer.from(str + '\0'); return Buffer.concat([b, Buffer.alloc((4 - b.length % 4) % 4)]); };
      const sock = dgram.createSocket('udp4');
      await new Promise(r => sock.send(Buffer.concat([pad('/lasercube/cue/10'), pad(',')]), OSC_PORT, '127.0.0.1', r));
      sock.close();
      s = await waitFor(page, s => s.active_cue === 10, 1000);
      check('OSC /lasercube/cue/10 plays the clip', s.active_cue === 10 && s.pattern === 'clip', `cue=${s.active_cue}`);
    }

    // ---- Converted video clip import (.llvclip) ----
    {
      const clip = {
        format: 'lasercube-video-clip', version: 1, name: 'ui logo', fps: 10, playback: 'loop',
        converter: 'video_sim', source: '0'.repeat(64), start: 0, end: 200000,
        recipe: { width: 320, look: 'Colour Outline', threshold: 100, blur: 1.0, detail: 1.25, stability: 0.25 },
        frames: [
          { points: [[0, 0, 255, 0, 0, 1], [0, 400, 0, 0, 0, 0]], kept: 1, warning: '' },
          { points: [[200, 0, 0, 255, 0, 1], [200, 400, 0, 0, 0, 0]], kept: 1, warning: '' },
        ],
      };
      await page.click('#tabClips');
      await page.setInputFiles('#clipFiles', [{
        name: 'ui-logo.llvclip', mimeType: 'application/json',
        buffer: Buffer.from(JSON.stringify(clip)),
      }]);
      await page.waitForFunction(() => /ui logo/.test(document.getElementById('clipInfo').textContent), null, { timeout: 5000 }).catch(() => {});
      const vid = (await api(page, 'GET', '/api/media')).items.find(i => i.kind === 'Video');
      check('Converted .llvclip imports as a 2-frame item', !!vid && vid.name === 'ui logo' && vid.frames === 2 && vid.fps === 10, vid ? `${vid.name} ${vid.fps} fps` : 'missing');
      let s = await state(page);
      check('Video import leaves the console DISARMED', s.output_state === 'disarmed', s.output_state);
      await page.click('#btnClipPlay');
      s = await waitFor(page, st => st.pattern === 'clip' && st.active_cue === 10 && st.clip && st.clip.name === 'ui logo');
      check('Play puts the video on pad 10 without arming', s.pattern === 'clip' && s.active_cue === 10 && s.clip.name === 'ui logo' && s.output_state === 'disarmed',
        `pattern=${s.pattern} cue=${s.active_cue} out=${s.output_state}`);
      await page.click('#clipFpsNum');
      await page.keyboard.press('Escape');
      s = await waitFor(page, st => st.output_state === 'disarmed' || st.output_state === 'armed', 1000);
      check('Esc blacks out with focus in the clip rate field', s.output_state !== 'laser_on');
      const scroll = await page.evaluate(() => document.documentElement.scrollHeight <= window.innerHeight + 1);
      check('Clips tab with a video clip does not page-scroll', scroll);
      await api(page, 'POST', '/api/cue', { id: 1 });
    }

    // ---- T201: media picker, any pad (media spec v2 4.6, S3, S9) ----
    {
      const names = async () => page.$$eval('.media-name', els => els.map(e => e.textContent));
      const chip = k => page.locator('.media-chip', { hasText: new RegExp(`^${k}$`) }).click();
      // Choose an item in the tab that holds it.
      const pick = async n => {
        const row = page.locator('.media-row', { hasText: n });
        if (!await row.count()) await page.click('.media-tab[aria-selected="false"]');
        await row.click();
      };
      const firstLine = id => page.textContent(`#cue-${id} .cue-num`).catch(() => '');
      await api(page, 'POST', '/api/disarm');
      await page.click('#tabClips');
      const own = async () => page.$$eval('.media-row:not([id^="media-pattern-"]) .media-name', els => els.map(e => e.textContent));
      const tab = n => page.locator('.media-tab', { hasText: n }).click();
      await tab('Scanner');
      const scanner = await own();
      await tab('Images & video');
      check('Picker lists every imported item, each in one tab', scanner.length === 2 && (await own()).join() === 'ui logo', `${scanner.join(', ')} | ${(await own()).join(', ')}`);
      await chip('Video');
      check('Kind chip filters the list', (await names()).join() === 'ui logo', (await names()).join(', '));
      await chip('All');
      await tab('Scanner');
      await page.fill('#mediaSearch', 'demo');
      check('Search filters the list', (await names()).length === 1 && /demo/.test((await names())[0]), (await names()).join(', '));
      await page.fill('#mediaSearch', 'zzz');
      check('Search with no match says so', /Nothing matches/.test(await page.textContent('#mediaEmpty')) && await page.isVisible('#mediaEmpty'));
      await page.fill('#mediaSearch', '');

      // S9: Space and Esc black out, also from the search field.
      for (const key of ['Space', 'Escape']) {
        await goLive(page);
        await page.click('#mediaSearch');
        await page.keyboard.press(key);
        const st = await waitFor(page, x => x.output_state !== 'laser_on', 1000);
        check(`${key} blacks out from the media search field`, st.output_state === 'armed' && await page.inputValue('#mediaSearch') === '', st.output_state);
      }
      await api(page, 'POST', '/api/disarm');

      // The preview draws source frames and says that it is not the output.
      await pick('demo');
      const lit = () => page.$eval('#mediaPreview', cv => {
        const d = cv.getContext('2d').getImageData(0, 0, cv.width, cv.height).data;
        let n = 0; for (let i = 0; i < d.length; i += 4) if (Math.max(d[i], d[i + 1], d[i + 2]) > 100) n++;
        return n;
      });
      let drawn = 0;
      for (let i = 0; i < 30 && !drawn; i++) { await sleep(50); drawn = await lit(); }
      check('Source preview draws the selected item, labeled as before the filter',
        drawn > 20 && /before output filter/.test(await page.textContent('#mediaCaption')), `${drawn} lit px`);

      // Assigning replaces a pad's pattern, so put the show back at the end.
      const saved = await api(page, 'GET', '/api/show');

      // Assign mode: pick the item, then the pad. S3: the output stays put.
      await api(page, 'POST', '/api/cue', { id: 1 });
      await goLive(page);
      await page.click('#btnMediaAssign');
      check('Assign mode shows the pads and a Cancel', await page.isVisible('#assignBar') && await page.isVisible('#cueGrid.assigning'));
      await page.click('#assignCancel');
      check('Cancel leaves assign mode with nothing changed', await page.isHidden('#assignBar') && await page.isVisible('#panelClips')
        && !(await state(page)).cues.some(c => c.id !== 10 && c.media));
      await page.click('#btnMediaAssign');
      await page.click('#cue-1');
      let s = await waitFor(page, x => x.media.pending);
      check('Assigning to the playing pad changes nothing on air (S3)',
        s.active_cue === 1 && !s.media.playing && s.pattern !== 'media' && s.output_state === 'laser_on' && s.media.pending.cue === 1,
        `pattern=${s.pattern} pending=${JSON.stringify(s.media.pending)}`);
      await page.waitForFunction(() => /Next fire/.test(document.querySelector('#cue-1 .cue-num').textContent), null, { timeout: 3000 }).catch(() => {});
      check('The pad says what its next fire plays', /Next fire: demo/.test(await firstLine(1)), await firstLine(1));
      if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/media-pending.png` });
      await page.click('#cue-1');
      s = await waitFor(page, x => x.media.playing);
      check('Firing the pad plays the item and clears the note', s.media.playing && s.media.playing.cue === 1 && !s.media.pending, JSON.stringify(s.media));
      await api(page, 'POST', '/api/disarm');

      // An empty pad opens the picker for that pad.
      const empty = await page.$eval('.cue.empty', el => Number(el.getAttribute('aria-label').match(/\d+/)[0])).catch(() => 0);
      if (empty) {
        await page.click('.cue.empty');
        check('An empty pad opens the picker for it', await page.isVisible('#pickBar') && (await page.textContent('#btnMediaAssign')).includes(String(empty)), await page.textContent('#pickText'));
        await pick('ui logo');
        await page.click('#btnMediaAssign');
        s = await waitFor(page, x => x.cues.some(c => c.id === empty && c.media));
        check('The empty pad now holds the item', s.cues.some(c => c.id === empty && c.media && c.media.name === 'ui logo'), `pad ${empty}`);
      } else check('An empty pad opens the picker for it', false, 'no empty pad found');

      // Rename, then delete: refused while a pad uses it.
      await page.click('#tabClips');
      await pick('ui logo');
      await page.click('#btnMediaRename');
      await page.fill('#mediaName', '');
      await page.type('#mediaName', 'big logo');
      await page.keyboard.press('Enter');
      await page.waitForFunction(() => /big logo/.test(document.getElementById('mediaList').textContent), null, { timeout: 3000 }).catch(() => {});
      check('Rename takes a name with a space', (await names()).includes('big logo'), (await names()).join(', '));
      const before = (await api(page, 'GET', '/api/media')).items.length;
      await page.click('#btnMediaDelete');
      check('Delete asks inline first', await page.isVisible('#mediaDeleteConfirm') && (await api(page, 'GET', '/api/media')).items.length === before);
      await page.click('#mediaDeleteYes');
      await page.waitForFunction(() => document.getElementById('mediaNote').dataset.bad === '1', null, { timeout: 3000 }).catch(() => {});
      check('An item a pad uses is not deleted, and the message says why', (await api(page, 'GET', '/api/media')).items.length === before, await page.textContent('#mediaNote'));
      for (const c of (await state(page)).cues.filter(c => c.media && c.media.name.includes('logo'))) await api(page, 'POST', '/api/cue_media', { cue: c.id, media: null });
      await page.click('#btnMediaDelete');
      await page.click('#mediaDeleteYes');
      await page.waitForFunction(() => !/big logo/.test(document.getElementById('mediaList').textContent), null, { timeout: 3000 }).catch(() => {});
      check('An unused item is deleted after the confirm', !(await names()).includes('big logo'), (await names()).join(', '));

      // A long library scrolls in its own box, never the page.
      const many = Array.from({ length: 12 }, (_, i) => ({ name: `shape ${String.fromCharCode(97 + i)}.svg`, mimeType: 'image/svg+xml',
        buffer: Buffer.from(`<svg viewBox="0 0 100 100"><path d="M 10 10 L ${90 - i * 5} 20 L 50 ${90 - i * 3} Z" stroke="#${i % 2 ? '00ff66' : 'ff3366'}"/></svg>`) }));
      await page.setInputFiles('#clipFiles', many);
      await page.waitForFunction(() => document.querySelectorAll('.media-row').length >= 14, null, { timeout: 8000 }).catch(() => {});
      const was = page.viewportSize();
      for (const theme of ['dark', 'light']) {
        await page.evaluate(t => applyTheme(t), theme);
        for (const [w, h] of [[1440, 900], [1920, 1080]]) {
          await page.setViewportSize({ width: w, height: h });
          await sleep(400);
          const g = await page.evaluate(() => {
            const d = document.documentElement, l = document.getElementById('mediaList'), p = document.getElementById('panelClips');
            return { page: d.scrollHeight <= innerHeight + 1 && d.scrollWidth <= innerWidth + 1, list: l.scrollHeight > l.clientHeight, row: l.querySelector('.media-row').offsetHeight,
              wide: p.scrollWidth <= p.clientWidth + 1, pane: `${p.parentElement.scrollHeight}/${p.parentElement.clientHeight}` };
          });
          const reach = await page.evaluate(() => {
            const pane = document.getElementById('panelClips').parentElement;
            document.getElementById('mediaNote').textContent = '';
            pane.scrollTop = 0;
            const at = q => Math.round(document.querySelector(q).getBoundingClientRect().bottom);
            return { assign: at('#btnMediaAssign'), pane: Math.round(pane.getBoundingClientRect().bottom), list: at('#mediaList'), chips: at('.media-filter') };
          });
          check(`Picker at ${w}x${h} ${theme}: preview and Assign show without scrolling the pane`, reach.assign <= reach.pane + 1, JSON.stringify(reach));
          check(`Picker at ${w}x${h} ${theme}: no page scroll, list scrolls in its own box`, g.page && g.list && g.wide && g.row === 44, JSON.stringify(g));
          if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/media-${theme}-${w}x${h}.png` });
        }
      }
      await page.evaluate(() => applyTheme('dark'));
      await page.setViewportSize(was);
      await api(page, 'POST', '/api/show', saved);
      await api(page, 'POST', '/api/cue', { id: 1 });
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
      await api(p2, 'POST', '/api/disarm');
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
      await api(p2, 'POST', '/api/disarm');
      camFresh = true;
      await sleep(300);
      await p2.click('#btnArm');
      await sleep(300);
      const opened = await p2.evaluate(() => document.getElementById('estopDlg').open);
      s = await state(p2);
      check('Fresh camera: ARM skips the manual check', !opened && s.output_state === 'armed', `dialog=${opened} state=${s.output_state}`);
      await api(p2, 'POST', '/api/disarm');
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
      await page.evaluate(() => LCSetup.open('diag'));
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
      await api(page, 'POST', '/api/disarm');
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
      await api(page, 'POST', '/api/disarm');
      cam = null;
      await page.evaluate(() => LCSetup.close());
      await page.unrouteAll({ behavior: 'ignoreErrors' });
    }

    // ---- T25: keep-out mask editor and scale/offset controls ----
    {
      await api(page, 'POST', '/api/disarm');
      await page.click('#dockTabZones');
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

      await page.click('#dockTabGeometry');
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
      // T261: Size scales X and Y together and keeps the shape.
      {
        const box = s => {
          const q = s.preview.filter(p => p.lit), xs = q.map(p => p.x), ys = q.map(p => p.y);
          return (Math.max(...xs) - Math.min(...xs)) / (Math.max(...ys) - Math.min(...ys));
        };
        const size = async v => {
          await page.evaluate(v => {
            const el = document.getElementById('geoSize');
            for (const step of [10, 57, v]) { el.value = step; el.dispatchEvent(new Event('input')); }
            el.dispatchEvent(new Event('change'));
          }, v);
        };
        const shape = box(await state(page));
        await size(50);
        s = await waitFor(page, s => Math.abs(s.safety.scale_x - 0.5) < 1e-3 && Math.abs(s.safety.scale_y - 0.5) < 1e-3, 1500);
        await sleep(200);
        const half = box(await state(page));
        check('Size 50% scales X and Y together and keeps the shape', Math.abs(s.safety.scale_x - 0.5) < 1e-3 && Math.abs(s.safety.scale_y - 0.5) < 1e-3 && Math.abs(half - shape) < 0.05, `x=${s.safety.scale_x} y=${s.safety.scale_y} w/h ${shape.toFixed(2)} -> ${half.toFixed(2)}`);
        await page.fill('#geoScaleX', '100');
        await page.dispatchEvent('#geoScaleX', 'change');
        await waitFor(page, s => Math.abs(s.safety.scale_x - 1) < 1e-3, 1500);
        await page.evaluate(() => document.activeElement.blur());
        await sleep(300);
        const read = await page.textContent('#geoSizeVal');
        await size(80);
        s = await waitFor(page, s => Math.abs(s.safety.scale_x - 0.8) < 1e-3, 1500);
        check('Size keeps an X/Y trim in proportion, and the readout shows both', read === 'X 100% Y 50%' && Math.abs(s.safety.scale_x - 0.8) < 1e-3 && Math.abs(s.safety.scale_y - 0.4) < 1e-3, `${read} -> x=${s.safety.scale_x} y=${s.safety.scale_y}`);
        await page.click('#btnGeoReset');
        await waitFor(page, s => s.safety.scale_x === 1 && s.safety.scale_y === 1, 1500);
        await sleep(1900);
        const calm = await page.isHidden('#edgeNote');
        await size(150);
        const cut = await page.waitForSelector('#edgeNote', { state: 'visible', timeout: 2000 }).then(() => true, () => false);
        await page.click('#btnGeoReset');
        const gone = await page.waitForSelector('#edgeNote', { state: 'hidden', timeout: 4000 }).then(() => true, () => false);
        check('Edge note shows only while the safety zone cuts the picture', calm && cut && gone, `calm=${calm} cut=${cut} gone=${gone}`);
        await waitFor(page, s => s.safety.scale_x === 1, 1500);
      }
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

      // ---- T179: bow and wide angle (sliders, arrow keys, Reset and Undo) ----
      {
        const lens = s => [s.safety.bow_x, s.safety.bow_y, s.safety.flat_field_half_angle_deg].map(v => Math.round(v * 1000) / 1000).join(' ');
        const want = v => waitFor(page, s => lens(s) === v, 1500);
        const reads = () => page.evaluate(() => ['bowXVal', 'bowYVal', 'flatFieldVal'].map(id => document.getElementById(id).textContent).join(' '));
        const reach = s => Math.max(...s.preview.filter(p => p.lit).map(p => Math.hypot(p.x, p.y)));
        const lit = (await state(page)).output_state;
        const flat = reach(await state(page));
        await page.focus('#bowX');
        for (let i = 0; i < 3; i++) await page.keyboard.press('ArrowLeft');
        s = await want('-0.03 0 0');
        check('Bow X: arrow keys step 1%, and the engine has it', lens(s) === '-0.03 0 0' && await reads() === '-3% 0% 0°', `${lens(s)} · ${await reads()}`);
        await page.keyboard.press('Home');
        await page.focus('#bowY');
        await page.keyboard.press('End');
        await page.focus('#flatField');
        await page.keyboard.press('End');
        s = await want('-0.25 0.25 35');
        check('Bow and wide angle stop at 25% and 35°', lens(s) === '-0.25 0.25 35' && await reads() === '-25% 25% 35°', `${lens(s)} · ${await reads()}`);
        check('A screen reader hears the unit', await page.getAttribute('#flatField', 'aria-valuetext') === '35°');
        await page.focus('#bowY');
        await page.keyboard.press('Home');
        await want('-0.25 -0.25 35');
        s = await waitFor(page, s => Math.abs(reach(s) - flat) > 0.005, 1500);
        check('The preview shows the corrected picture, the output state does not change', Math.abs(reach(s) - flat) > 0.005 && s.output_state === lit, `reach ${flat.toFixed(3)} to ${reach(s).toFixed(3)} · ${s.output_state}`);
        await page.click('#btnLensReset');
        s = await want('0 0 0');
        check('Reset bow and angle clears all three', lens(s) === '0 0 0' && await reads() === '0% 0% 0°', `${lens(s)} · ${await reads()}`);
        await sleep(500); // a second click inside 500 ms is a double click
        await page.click('#btnLensReset');
        s = await want('-0.25 -0.25 35');
        check('Undo brings them back', lens(s) === '-0.25 -0.25 35', lens(s));
        // A finer value from a show file is kept when something else is edited.
        await api(page, 'POST', '/api/config', { safety: { ...s.safety, bow_x: 0.125, bow_y: 0, flat_field_half_angle_deg: 22.5 } });
        await page.waitForFunction(() => document.getElementById('bowXVal').textContent === '12.5%', null, { timeout: 2000 }).catch(() => {});
        await page.fill('#geoOffX', '0.1');
        await page.dispatchEvent('#geoOffX', 'change');
        s = await waitFor(page, s => Math.abs(s.safety.offset_x - 0.1) < 1e-3, 1500);
        check('Another edit does not round them', lens(s) === '0.125 0 22.5' && Math.abs(s.safety.offset_x - 0.1) < 1e-3, lens(s));
        const bad = [];
        const was = page.viewportSize();
        for (const light of [false, true]) {
          await page.evaluate(l => applyTheme(l ? 'light' : 'dark'), light);
          for (const [w, h] of [[1440, 900], [1280, 720], [375, 812]]) {
            await page.setViewportSize({ width: w, height: h });
            if (!await page.isVisible('#dockGeometry')) await page.click('#dockTabGeometry');
            for (const id of ['bowX', 'bowY', 'flatField', 'btnLensReset']) {
              const m = await page.evaluate(id => {
                const el = document.getElementById(id);
                el.scrollIntoView({ block: 'nearest' });
                const r = el.getBoundingClientRect(), hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
                return { hit: hit === el, wide: r.width > 60 && r.right <= innerWidth, scroll: document.documentElement.scrollHeight > innerHeight + 1 };
              }, id);
              if (!m.hit || !m.wide || m.scroll) bad.push(`${light ? 'light' : 'dark'} ${w}x${h} ${id} ${JSON.stringify(m)}`);
            }
            if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/bow-${light ? 'light' : 'dark'}-${w}x${h}.png` });
            if (w === 375) await page.click('#dockTabGeometry'); // phone: leave the tab closed again
          }
        }
        await page.evaluate(() => applyTheme('dark'));
        await page.setViewportSize(was);
        check('Bow controls can be reached at every size in both themes, no page scroll', bad.length === 0, bad.join(' · '));
        await page.click('#btnLensReset');
        await page.click('#btnGeoReset');
        s = await waitFor(page, s => lens(s) === '0 0 0' && s.safety.offset_x === 0, 1500);
        check('And back to none', lens(s) === '0 0 0' && s.safety.offset_x === 0, lens(s));
      }
      await api(page, 'POST', '/api/disarm');
    }

    // ---- T260: Output filter tabs, position pad, Move tool ----
    {
      for (const [w, h] of [[1440, 900], [1280, 720], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        const bad = [];
        for (const [tab, id] of [['Geometry', 'posPad'], ['Zones', 'ymin'], ['Color', 'cbPreset'], ['Show', 'btnLogExport'], ['Level', 'outRing']]) {
          await page.click('#dockTab' + tab);
          const m = await page.evaluate(id => {
            const seen = el => { const r = el.getBoundingClientRect(); const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return r.width > 0 && r.bottom <= innerHeight && !!hit && (el.contains(hit) || hit.contains(el)); };
            return { control: seen(document.querySelector(`[data-pick="${id}"]`) || document.getElementById(id)), dimmer: seen(document.getElementById('dimmer')), blackout: seen(document.getElementById('btnBlackout')),
              open: [...document.querySelectorAll('.dock-pane')].filter(e => e.offsetParent).length, scroll: document.documentElement.scrollHeight > innerHeight + 1 };
          }, id);
          if (!m.control || !m.dimmer || !m.blackout || m.open !== 1 || m.scroll) bad.push(`${tab} ${JSON.stringify(m)}`);
        }
        check(`Each Output filter tab opens in one click, dimmer and Blackout stay, at ${w}x${h}`, bad.length === 0, bad.join(' · '));
      }
      await page.click('#dockTabLevel'); // phone: leave the tab closed again
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.click('#dockTabGeometry');
      const near = (a, b) => Math.abs(a - b) < 0.025;
      const offs = (x, y) => waitFor(page, s => near(s.safety.offset_x, x) && near(s.safety.offset_y, y), 1500);
      let s = await goLive(page);
      const pad = await page.locator('#posPad').boundingBox();
      await page.mouse.click(pad.x + pad.width * 0.75, pad.y + pad.height * 0.25);
      s = await offs(0.4, 0.4);
      check('Position pad places the picture', near(s.safety.offset_x, 0.4) && near(s.safety.offset_y, 0.4), `${s.safety.offset_x} ${s.safety.offset_y}`);
      await page.click('#btnCenter');
      s = await offs(0, 0);
      check('Center puts the picture back in the middle', s.safety.offset_x === 0 && s.safety.offset_y === 0);

      const sc = await page.locator('#scope').boundingBox();
      const mid = [sc.x + sc.width / 2, sc.y + sc.height / 2];
      const unit = sc.width / 2 / await page.evaluate(() => view.h); // screen px per field unit: the preview is zoomed to the zone
      const dragBy = async (dx, dy) => { await page.mouse.move(...mid); await page.mouse.down(); await page.mouse.move(mid[0] + dx * unit, mid[1] - dy * unit, { steps: 5 }); await page.mouse.up(); };
      await dragBy(0.3, 0.2);
      await sleep(250);
      s = await state(page);
      check('Dragging the preview does nothing while the Move tool is off', s.safety.offset_x === 0 && s.safety.offset_y === 0);
      await page.keyboard.press('m');
      await dragBy(0.3, 0.2);
      s = await offs(0.3, 0.2);
      check('Move tool: the picture follows the pointer', near(s.safety.offset_x, 0.3) && near(s.safety.offset_y, 0.2), `${s.safety.offset_x} ${s.safety.offset_y}`);
      await page.click('#btnMoveCenter');
      await offs(0, 0);
      await page.check('#flipX');
      await dragBy(0.3, 0);
      s = await offs(-0.3, 0);
      const cx = s => { const xs = s.preview.filter(p => p.lit).map(p => p.x); return (Math.min(...xs) + Math.max(...xs)) / 2; };
      await sleep(200);
      check('Move tool: right is still right with Flip X on', near(s.safety.offset_x, -0.3) && cx(await state(page)) > 0.05, `offset ${s.safety.offset_x} centre ${cx(await state(page)).toFixed(2)}`);
      await page.uncheck('#flipX');
      await page.mouse.move(...mid);
      for (let i = 0; i < 4; i++) { await page.mouse.wheel(0, 100); await sleep(40); }
      s = await waitFor(page, s => s.safety.scale_x < 0.95, 1500);
      await sleep(200);
      s = await state(page);
      check('Move tool: scrolling down makes the picture smaller, same shape', s.safety.scale_x < 0.95 && Math.abs(s.safety.scale_x - s.safety.scale_y) < 0.001 && s.output_state === 'laser_on', `${s.safety.scale_x} ${s.safety.scale_y} ${s.output_state}`);
      await page.keyboard.press('Space');
      s = await waitFor(page, s => s.output_state === 'armed', 1500);
      check('Space is still Blackout with the Move tool on', s.output_state === 'armed', s.output_state);
      await page.click('#btnMoveReset');
      s = await waitFor(page, s => s.safety.scale_x === 1 && s.safety.offset_x === 0, 1500);
      check('Move tool Reset restores size and position', s.safety.scale_x === 1 && s.safety.scale_y === 1 && s.safety.offset_x === 0 && s.safety.offset_y === 0);
      await page.keyboard.press('m');
      check('M turns the Move tool off again', await page.evaluate(() => document.getElementById('moveHud').hidden));
      await api(page, 'POST', '/api/disarm');
      await page.click('#dockTabLevel');
    }

    // ---- T20: colour balance presets ----
    {
      await page.click('#dockTabColor');
      await page.waitForFunction(() => document.querySelectorAll('#cbPreset option').length > 1, null, { timeout: 3000 });
      const opts = await page.$$eval('#cbPreset option', o => o.map(x => x.value));
      check('Colour presets load from /api/color_presets', opts.includes('default') && opts.includes('white_power'), opts.join(','));
      await api(page, 'POST', '/api/disarm');
      const dim0 = (await state(page)).safety.brightness_cap;
      await page.selectOption('#cbPreset', 'white_power', { force: true });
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
      await page.selectOption('#cbPreset', 'default', { force: true });
      s = await waitFor(page, s => ['r', 'g', 'b'].every(k => s.safety.color_balance[k].max === 1 && s.safety.color_balance[k].gamma === 1 && s.safety.color_balance[k].min === 0));
      check('Default preset restores identity colour balance', ['r', 'g', 'b'].every(k => s.safety.color_balance[k].max === 1 && s.safety.color_balance[k].gamma === 1 && s.safety.color_balance[k].min === 0), JSON.stringify(s.safety.color_balance));
      await page.click('#dockTabLevel');
    }

    // ---- T50: text contrast (WCAG AA) at the three sizes ----
    {
      const audit = () => {
        const parse = c => { const mix = /^color\(srgb ([^)]+)\)$/.exec(c); if (mix) { const v = mix[1].split(/[ /]+/).map(Number); return [v[0] * 255, v[1] * 255, v[2] * 255, v.length > 3 ? v[3] : 1]; } const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1]; };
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
          header: getComputedStyle(document.querySelector('header.status')).backgroundColor,
          stage: getComputedStyle(document.querySelector('.frame')).backgroundColor,
          blackout: bo,
          danger: !!(rgb && rgb[0] > rgb[1] + 20 && rgb[0] > rgb[2] + 20),
        };
      });
      const t0 = await theme();
      check('Console starts in the dark theme', t0.t === 'dark', JSON.stringify(t0.t));
      await page.click('[data-menu="view"]');
      await page.click('[data-item="theme"]');
      await sleep(200);
      const t1 = await theme();
      check('View menu switches to the light theme; preview stays dark; BLACKOUT stays red',
        t1.t === 'light' && t1.header !== t0.header && t1.stage === t0.stage && t0.danger && t1.danger, `${t1.t} stage ${t1.stage} blackout ${t1.blackout}`);
      await page.reload();
      await page.waitForSelector('#menubar');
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
      await page.click('[data-menu="view"]');
      await page.click('[data-item="theme"]');
      await sleep(200);
      check('View menu switches back to dark', (await theme()).t === 'dark');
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
      await api(p3, 'POST', '/api/disarm');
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
      // Dave 2026-12-21: Link read "None" with a red Diagnostics dot and nothing said why or what to do.
      const help = await p3.evaluate(() => ({
        link: document.getElementById('tLink').textContent, linkTitle: document.getElementById('linkCell').title,
        sub: document.getElementById('stageMsgSub').textContent,
        usbHelp: document.getElementById('usbHelp').hidden ? '' : document.getElementById('usbHelp').textContent }));
      check('No cube linked: Link says No cube and its tooltip says why and what to do',
        help.link === 'No cube' && /No LaserCube on USB/.test(help.linkTitle) && /Connect cube/.test(help.linkTitle) && /disarmed/i.test(help.linkTitle),
        `${help.link} · ${help.linkTitle}`);
      check('No cube linked: stage message and Diagnostics give the next step',
        /Connect cube/.test(help.sub) && /plug the cube's USB cable/i.test(help.usbHelp), `${help.sub} · ${help.usbHelp}`);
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
      await api(page, 'POST', '/api/disarm');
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
      await page.evaluate(() => LCSetup.open('diag'));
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
      await page.evaluate(() => LCSetup.close());
    }

    // ---- T235: Blackout stays ARMED, Disarm is its own button ----
    {
      await api(page, 'POST', '/api/disarm');
      await waitFor(page, s => s.output_state === 'disarmed');
      await sleep(300);
      check('Disarm button is disabled while DISARMED', await page.isDisabled('#btnDisarm'));
      const labels = await page.evaluate(() => ['btnBlackout', 'btnDisarm', 'btnLaserOn', 'btnArm']
        .map(id => document.getElementById(id).textContent.replace(/\s+/g, ' ').trim()));
      check('Blackout, Disarm, Laser on and Arm read differently, and say what they do',
        new Set(labels.map(l => l.split(' ')[0].toLowerCase())).size === 4
          && /stays armed/i.test(labels[0]) && /arm again/i.test(labels[1]), labels.join(' | '));
      // Blackout from a DISARMED console never arms.
      await page.click('#btnBlackout');
      await sleep(200);
      check('Blackout while DISARMED stays DISARMED', (await state(page)).output_state === 'disarmed');
      // LASER ON -> Blackout: dark, ARMED, and Laser on relights with no Arm step.
      await goLive(page);
      await page.click('#btnBlackout');
      let s = await waitFor(page, s => s.output_state === 'armed', 1000);
      check('Blackout button: laser off, stays ARMED', s.output_state === 'armed' && !s.preview.some(p => p.lit), s.output_state);
      await page.waitForFunction(() => !document.getElementById('btnLaserOn').disabled, null, { timeout: 2000 }).catch(() => {});
      check('After Blackout, Laser on is enabled and Disarm is enabled',
        !(await page.isDisabled('#btnLaserOn')) && !(await page.isDisabled('#btnDisarm')));
      await page.click('#btnLaserOn');
      s = await waitFor(page, s => s.output_state === 'laser_on', 1500);
      check('Laser on relights after Blackout without Arm', s.output_state === 'laser_on', s.output_state);
      // Disarm from LASER ON: full stop, Laser on disabled until Arm.
      await page.click('#btnDisarm');
      s = await waitFor(page, s => s.output_state === 'disarmed', 1000);
      await page.waitForFunction(() => document.getElementById('btnLaserOn').disabled, null, { timeout: 2000 }).catch(() => {});
      check('Disarm button: laser off and DISARMED, Laser on needs Arm again',
        s.output_state === 'disarmed' && (await page.isDisabled('#btnLaserOn')), s.output_state);
      const ev = await api(page, 'GET', '/api/events?since=0');
      const msgs = (ev.events || ev || []).map(e => e.message || '').slice(-6).join(' | ');
      check('The event log tells Blackout (stays ARMED) and Disarm apart',
        /Blackout · laser off, stays ARMED/.test(msgs) && /Disarm · DISARMED/.test(msgs), msgs);
      // Disarm from ARMED (dark) also disarms.
      await api(page, 'POST', '/api/arm_step');
      await page.click('#btnDisarm');
      s = await waitFor(page, s => s.output_state === 'disarmed', 1000);
      check('Disarm from ARMED disarms', s.output_state === 'disarmed');
      for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(200);
        const m = await page.evaluate(() => {
          const r = id => document.getElementById(id).getBoundingClientRect();
          const inV = q => q.width > 0 && q.top >= 0 && q.left >= 0 && q.bottom <= innerHeight && q.right <= innerWidth;
          const d = r('btnDisarm'), b = r('btnBlackout'), o = r('btnLaserOn');
          const overlap = (p, q) => !(p.right <= q.left || q.right <= p.left || p.bottom <= q.top || q.bottom <= p.top);
          return { disarm: inV(d), blackout: inV(b), on: inV(o), apart: !overlap(d, b) && !overlap(d, o),
            disarmH: Math.round(d.height), smallH: Math.round(b.height) };
        });
        check(`Disarm, Laser on and Blackout all on screen and apart at ${w}x${h}`, m.disarm && m.blackout && m.on && m.apart && m.disarmH >= 40, JSON.stringify(m));
      }
      await page.setViewportSize({ width: 1440, height: 900 });
    }

    // ---- T48: keyboard shortcuts help ----
    {
      const shown = () => page.evaluate(() => document.getElementById('keysHelp').offsetHeight > 0);
      await page.click('[data-menu="help"]');
      await page.click('[data-item="keys"]');
      check('Help menu opens the shortcuts list', await shown());
      await page.keyboard.press('Shift+Slash');
      check('? closes the shortcuts list', !(await shown()));
      await page.keyboard.press('Shift+Slash');
      check('? opens the shortcuts list', await shown());
      const s0 = await goLive(page);
      await page.keyboard.press('Escape');
      const s1 = await waitFor(page, s => s.output_state === 'armed', 1000);
      check('Esc blacks out with the shortcuts list open, which stays',
        s0.output_state === 'laser_on' && s1.output_state === 'armed' && await shown(), `${s0.output_state} -> ${s1.output_state}`);
      for (const [w, h] of [[1440, 900], [375, 812], [2560, 720]]) {
        await page.setViewportSize({ width: w, height: h });
        await sleep(200);
        const m = await page.evaluate(() => {
          const d = document.documentElement, k = document.getElementById('keysHelp').getBoundingClientRect();
          const p = document.getElementById('btnBlackout').getBoundingClientRect();
          const hit = document.elementFromPoint(p.left + p.width / 2, p.top + p.height / 2);
          return { scroll: d.scrollHeight > d.clientHeight || d.scrollWidth > d.clientWidth || d.scrollLeft > 0 || d.scrollTop > 0 || document.body.scrollLeft > 0,
            inView: k.top >= 0 && k.right <= innerWidth, panicOnTop: !!(hit && hit.closest('#btnBlackout')),
            pastEdge: [...document.querySelectorAll('body *')].filter(el => {
              const q = el.getBoundingClientRect();
              if (!q.width || q.right <= innerWidth + 1) return false;
              for (let a = el.parentElement; a; a = a.parentElement) if (/auto|scroll/.test(getComputedStyle(a).overflowX)) return false;
              return true;
            }).map(el => (el.id || el.className || el.tagName).toString().slice(0, 24) + ':' + Math.round(el.getBoundingClientRect().right)).slice(0, 6),
            blackoutRight: Math.round(p.right) };
        });
        check(`Shortcuts list fits, BLACKOUT stays on top, nothing past the right edge at ${w}x${h}`, !m.scroll && m.inView && m.panicOnTop && m.pastEdge.length === 0 && m.blackoutRight <= w, JSON.stringify(m));
        if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/keys-${w}x${h}.png` });
      }
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.keyboard.press('Shift+Slash');
    }

    // ---- Output filter scrolls clear of the Arm / Laser on / Disarm footer ----
    {
      await page.setViewportSize({ width: 1440, height: 820 });
      await page.click('#dockTabZones');
      await sleep(200);
      const m = await page.evaluate(() => {
        const dock = document.getElementById('camMask').closest('.pn, .safety-dock');
        const cam = document.getElementById('camMask');
        const footer = document.querySelector('.dock');
        if (!dock || !cam || !footer) return { ok: false, reason: 'missing nodes' };
        cam.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        const camBox = cam.getBoundingClientRect();
        const dockBox = dock.getBoundingClientRect();
        const footBox = footer.getBoundingClientRect();
        const pageScroll = document.documentElement.scrollHeight <= window.innerHeight + 1;
        return {
          ok: camBox.top >= dockBox.top && camBox.bottom <= dockBox.bottom - 8 && camBox.bottom <= footBox.top - 8 && pageScroll,
          camBottom: Math.round(camBox.bottom),
          dockBottom: Math.round(dockBox.bottom),
          footTop: Math.round(footBox.top),
          gapDock: Math.round(dockBox.bottom - camBox.bottom),
          gapFoot: Math.round(footBox.top - camBox.bottom),
          pageScroll,
        };
      });
      check('Camera keep-out sits fully above the Arm footer with breathing room', m.ok, JSON.stringify(m));
      await page.setViewportSize({ width: 1440, height: 900 });
    }

    // ---- Blind questions, Live leaves Blind, watchdog colour, Output filter in Blind (Dave 2026-12-21) ----
    {
      const pb = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      await pb.goto(BASE);
      await pb.waitForFunction(() => document.getElementById('statePill').textContent.length > 0);
      await api(pb, 'POST', '/api/disarm');
      await api(pb, 'POST', '/api/mode', { op_mode: 'show' });
      await pb.click('#dockTabZones');
      const filterBox = () => pb.evaluate(() => {
        const dock = document.getElementById('camMask').closest('.pn, .safety-dock');
        dock.scrollTop = 0;
        const d = dock.getBoundingClientRect(), c = document.getElementById('camMask').getBoundingClientRect();
        return { h: Math.round(d.height), camShown: c.bottom <= d.bottom && c.top >= d.top };
      });
      const liveBox = await filterBox();
      const liveCue = (await state(pb)).active_cue;
      await api(pb, 'POST', '/api/blind', { action: 'enter' });
      await api(pb, 'POST', '/api/cue', { id: 3 }); // stage Horizon Fan
      await pb.waitForFunction(() => !document.getElementById('blindBar').hidden, null, { timeout: 3000 }).catch(() => {});
      const blindBox = await filterBox();
      const mini = [];
      const was = pb.viewportSize();
      for (const [w, h] of [[1440, 900], [2560, 720], [375, 812]]) {
        await pb.setViewportSize({ width: w, height: h });
        await sleep(150);
        mini.push(await pb.evaluate(() => { const r = document.getElementById('liveMiniCv').getBoundingClientRect(); return r.width / r.height; }));
      }
      await pb.setViewportSize(was);
      await sleep(150);
      check('Blind: the Live output box is square, so the picture is not stretched', mini.every(r => Math.abs(r - 1) < 0.02), mini.map(r => r.toFixed(2)).join(' '));
      check('Output filter keeps its height in Blind with a staged edit (Camera keep-out shows as in Live)',
        Math.abs(blindBox.h - liveBox.h) <= 1 && blindBox.camShown === liveBox.camShown, `live ${JSON.stringify(liveBox)} blind ${JSON.stringify(blindBox)}`);

      // Live/Forge switch keeps Blind and its staged edit, and says so.
      await api(pb, 'POST', '/api/mode', { op_mode: 'burn' });
      let sb = await api(pb, 'POST', '/api/mode', { op_mode: 'show' });
      await sleep(300);
      const barShown = await pb.evaluate(() => !document.getElementById('blindBar').hidden);
      check('Live/Forge switch keeps the staged Blind edit and the event line says so',
        sb.blind && sb.blind.edits === 1 && /1 staged edit kept/.test(sb.last_event || '') && barShown, `${sb.blind && sb.blind.edits} · ${sb.last_event} · bar=${barShown}`);

      // Live while Blind is on asks before it leaves Blind; nothing is dropped silently.
      await pb.click('#modeLive');
      await pb.waitForSelector('#askDlg[open]', { timeout: 2000 }).catch(() => {});
      const askText = await pb.evaluate(() => { const d = document.getElementById('askDlg'); return d.open ? d.textContent : ''; });
      sb = await state(pb);
      check('Live in Blind with a staged edit asks Apply, Discard or Keep editing', /Leave Blind/.test(askText) && /Apply to live/.test(askText) && /Discard/.test(askText) && /Keep editing/.test(askText) && sb.blind && sb.blind.edits === 1, askText.replace(/\s+/g, ' '));
      await pb.click('#askBtns button[data-v="keep"]');
      await sleep(200);
      sb = await state(pb);
      check('Keep editing stays in Blind with the edit', !!sb.blind && sb.blind.edits === 1);

      // A question open while the laser is ON must not stall the heartbeat (a confirm() did).
      await goLive(pb);
      await pb.click('#btnBlindDiscard');
      await pb.waitForSelector('#askDlg[open]', { timeout: 2000 }).catch(() => {});
      let beats = 0;
      const onReq = r => { if (r.url().endsWith('/api/heartbeat')) beats++; };
      pb.on('request', onReq);
      await sleep(1800); // longer than the 1.23 s watchdog
      pb.off('request', onReq);
      sb = await state(pb);
      const stillOpen = await pb.evaluate(() => document.getElementById('askDlg').open);
      check('Discard question open for 1.8 s: this tab keeps its heartbeat, laser stays ON',
        stillOpen && beats >= 5 && sb.output_state === 'laser_on' && sb.watchdog_ok, `open=${stillOpen} beats=${beats} ${sb.output_state} hb=${sb.heartbeat_age_ms} ms`);
      await pb.click('#askBtns button[data-v="discard"]');
      sb = await waitFor(pb, s => !s.blind, 1500);
      check('Discard answered: Blind closes, live output untouched', !sb.blind && sb.output_state === 'laser_on' && sb.active_cue === liveCue, `${sb.output_state} cue=${sb.active_cue} was ${liveCue}`);
      await api(pb, 'POST', '/api/disarm');
      await pb.close();

      // Late heartbeat while DISARMED reads amber, not red.
      const pw = await browser.newPage({ viewport: { width: 1440, height: 900 } });
      await patchJson(pw, '**/api/state', j => { j.watchdog_ok = false; j.heartbeat_age_ms = 1600; j.output_state = 'disarmed'; });
      await pw.goto(BASE);
      await sleep(600);
      const wd = await pw.evaluate(() => ({ stat: document.getElementById('wdStat').className, dot: document.getElementById('hbDot').className, cell: document.getElementById('wdCell').className, text: document.getElementById('wdStat').textContent }));
      check('Late heartbeat while disarmed is amber, not red', /late/.test(wd.stat) && !/tripped/.test(wd.stat) && !/tripped/.test(wd.dot) && /warn/.test(wd.cell), JSON.stringify(wd));
      await pw.close();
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
    await page.click('#modeForge');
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
      const srvV = spawn(BIN, ['serve', '--port', String(VPORT), '--osc-port', String(OSC_PORT + 3), '--media-dir', path.join(mediaDir, 'third')], {
        stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' },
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
        const s1 = await waitFor(vp, s => s.output_state === 'armed', 1500);
        check(`Blackout via ${label} (laser off, stays ARMED)`, s0.output_state === 'laser_on' && s1.output_state === 'armed', `${s0.output_state} -> ${s1.output_state}`);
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
      await vp.evaluate(() => LCSetup.open('diag'));
      await blackoutFrom('click with Diagnostics open', 'click');
      await vp.close();
      srvV.kill('SIGINT');
    }

    // T231: a background tab. Fake the page going hidden and back (the
    // heartbeat interval keeps running in headless Chromium, so the watchdog
    // stays quiet), then hold heartbeats back while hidden, as a throttled
    // background tab does, and check the watchdog still blacks out and the
    // banner says why. The watchdog limit itself is not touched.
    {
      const setVis = (v) => page.evaluate((vis) => {
        Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => vis });
        Object.defineProperty(document, 'hidden', { configurable: true, get: () => vis === 'hidden' });
        document.dispatchEvent(new Event('visibilitychange'));
      }, v);
      const lightUp = async () => {
        if ((await state(page)).output_state !== 'laser_on') {
          await api(page, 'POST', '/api/arm_step');
          await api(page, 'POST', '/api/laser_on');
          await waitFor(page, s => s.output_state === 'laser_on', 2000);
        }
      };
      await lightUp();
      await setVis('hidden');
      const hiddenTitle = await page.title();
      check('Hidden tab while LASER ON: the title warns', /Armed/.test(hiddenTitle), hiddenTitle);
      await sleep(300);
      await setVis('visible');
      await page.waitForSelector('#bgWarn:not([hidden])', { timeout: 3000 }).catch(() => {});
      const warn1 = await page.evaluate(() => ({ shown: !document.getElementById('bgWarn').hidden, text: document.getElementById('bgWarnText').textContent, title: document.title }));
      check('Back in front: banner explains background tabs and the watchdog', warn1.shown && /background/.test(warn1.text) && /watchdog/.test(warn1.text) && !/ARMED/.test(warn1.title), JSON.stringify(warn1));
      check('Short background stay keeps LASER ON (watchdog untouched)', (await state(page)).output_state === 'laser_on');
      await page.click('#bgWarnClose');
      check('Banner dismisses', await page.evaluate(() => document.getElementById('bgWarn').hidden));
      const noScroll = await page.evaluate(() => document.documentElement.scrollHeight <= window.innerHeight);
      check('Banner adds no page scroll', noScroll);
      // Throttled background tab: heartbeats stop arriving.
      await setVis('hidden');
      await page.route('**/api/heartbeat', r => r.abort());
      const tHid = Date.now();
      let st2 = await state(page);
      while (st2.output_state !== 'disarmed' && Date.now() - tHid < 4000) { await sleep(50); st2 = await state(page); }
      await page.unroute('**/api/heartbeat');
      check('Late heartbeats while hidden still trip the watchdog (fail-safe unchanged)', st2.output_state === 'disarmed', `out=${st2.output_state} after ${Date.now() - tHid} ms`);
      await setVis('visible');
      await page.waitForFunction(() => /blacked out/.test(document.getElementById('bgWarnText').textContent), null, { timeout: 3000 }).catch(() => {});
      const warn2 = await page.evaluate(() => document.getElementById('bgWarnText').textContent);
      check('Back in front after a watchdog blackout: banner says it blacked out', /watchdog blacked out/.test(warn2), warn2);
      await page.click('#bgWarnClose');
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
    console.error(e);
  } finally {
    await browser.close();
    server.kill('SIGINT');
    try { fs.rmSync(mediaDir, { recursive: true, force: true }); } catch (e) {}
  }
  console.log(`\n${results.filter(r => r.ok).length}/${results.length} UI checks passed`);
  process.exit(exitCode);
})();

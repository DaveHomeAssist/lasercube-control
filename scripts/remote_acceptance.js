#!/usr/bin/env node
// The watch remote end to end on the simulator (T277): turn it on in Setup,
// read the QR code off the screen, pair, run every command over the real
// listener, and remove the phone.
// Usage: node scripts/remote_acceptance.js <engine binary>
const { spawn } = require('child_process');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');
const jsQR = require('jsqr');
const playwright = require('playwright');
const { sign, pair, Remote } = require('./remote_client.js');

const BIN = process.argv[2] || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 31500), OSC_PORT = Number(process.env.LC_OSC_PORT || 31510), WATCH_PORT = Number(process.env.LC_WATCH_PORT || 31520);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-remote-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL ${name}${got === undefined ? '' : ` (got ${JSON.stringify(got)})`}`); }
}
const api = async (p, body) => (await fetch(BASE + p, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
const refused = p => p.then(() => 'answered', e => e.code || 'closed');

(async () => {
  // The shared samples, from this side too.
  const s = JSON.parse(fs.readFileSync(path.join(__dirname, '../remotes/protocol/samples.json')));
  check('sample device key', sign(Buffer.from(s.secret, 'hex'), 'device key', s.device, s.nonce, s.salt) === s.device_key);
  for (const m of s.messages) {
    const key = Buffer.from(s.device_key, 'hex');
    check(`sample ${m.name}`, sign(key, 'request', m.path, m.request) === m.request_signature && sign(key, 'answer', m.request_signature, m.answer) === m.answer_signature);
  }

  const engine = () => spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  const up = async () => { for (let i = 0; i < 80; i++) { try { await fetch(BASE + '/api/state'); return; } catch (_) { await sleep(100); } } };
  let server = engine(), browser;
  try {
    await up();
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    // After the restart below the console may offer the last session, over the
    // switch this test needs.
    await page.addLocatorHandler(page.locator('#lastShow'), () => page.click('#lastShowDismiss'));
    await page.goto(BASE);
    await page.waitForFunction(() => window.LCSetup && window.LCQr);
    const state = () => api('/api/state');
    const until = async (name, f) => { let v; for (let i = 0; i < 100; i++) { v = await f(); if (v) break; await sleep(60); } check(name, !!v); };
    const live = async () => { await page.click('#btnArm'); await until('armed', async () => (await state()).output_state === 'armed'); await page.click('#btnLaserOn'); await until('laser on', async () => (await state()).output_state === 'laser_on'); };

    // ---- Off by default.
    check('off at first', (await state()).inputs.watch.status === 'off');
    await page.evaluate(() => LCSetup.open('watch'));
    await page.waitForSelector('#suWatchNet option', { state: 'attached' });
    check('nothing can be added while it is off', await page.isDisabled('#suWatchAdd'));

    // ---- On, on this computer only (a CI machine has no phone network).
    await page.evaluate(() => { const e = document.getElementById('suWatchNet'); e.value = '127.0.0.1'; e.dispatchEvent(new Event('change')); });
    await page.fill('#su_watch_port', '80');
    check('a bad port says so', await page.isDisabled('#su_watch_apply') && /1024/.test(await page.innerText('#su_watch_hint')));
    await page.fill('#su_watch_port', String(WATCH_PORT));
    await page.click('#su_watch_on');
    await until('listening', async () => (await state()).inputs.watch.address === `127.0.0.1:${WATCH_PORT}`);
    const lamp = () => page.innerText('#su_watch_lamp');
    await until('the lamp says a watch is missing', async () => /No watch added/.test(await lamp()));

    // ---- Pair from the code on the screen.
    await page.click('#suWatchAdd');
    await page.waitForSelector('#suQr svg');
    check('the code counts down', await page.waitForFunction(() => /^1[12]\d s left$/.test(document.getElementById('suPairLeft').textContent), null, { timeout: 3000 }).then(() => true, () => false));
    const png = await page.locator('#suQr').screenshot();
    if (process.env.LC_SHOT) for (const t of ['dark', 'light']) { await page.evaluate(t => { document.documentElement.dataset.avTheme = t; }, t); await page.screenshot({ path: `${process.env.LC_SHOT}-${t}.png` }); }
    const px = await page.evaluate(async b64 => {
      const i = new Image(); i.src = `data:image/png;base64,${b64}`; await i.decode();
      const c = document.createElement('canvas'); c.width = i.width; c.height = i.height;
      const x = c.getContext('2d'); x.drawImage(i, 0, 0);
      return { w: i.width, h: i.height, d: [...x.getImageData(0, 0, i.width, i.height).data] };
    }, png.toString('base64'));
    const qr = jsQR(Uint8ClampedArray.from(px.d), px.w, px.h);
    check('a camera can read the code', !!qr && qr.data.startsWith('laserlive://pair?h=127.0.0.1&'));
    const phone = await pair(qr.data, 'Test phone');
    check('the code works once', await refused(pair(qr.data, 'Second')) === 401);
    await until('the code goes away', async () => !await page.isVisible('#suPair'));
    await until('the phone is listed', async () => /Test phone/.test(await page.innerText('#suPhones')));

    // ---- Every command, over the real listener.
    const remote = new Remote(phone);
    const hello = await remote.hello();
    check('hello has the pads', hello.pads.length === (await state()).cues.length && hello.status.output === 'disarmed');
    await live();
    let r = await remote.send({ type: 'cue', id: 3 });
    check('cue', r.ok && (await state()).active_cue === 3, r);
    r = await remote.send({ type: 'level', value: 0.35 });
    check('level', r.ok && Math.abs((await state()).safety.brightness_cap - 0.35) < 1e-4, r);
    // Time 0 is only late once the engine is over 2 s old.
    while (remote.now() < 2100) await new Promise(ok => setTimeout(ok, 50));
    r = await remote.send({ type: 'cue', id: 4 }, 0);
    check('a late cue is dropped', (await state()).active_cue === 3 && r.code === 'stale', r);
    for (const type of ['arm', 'laser_on']) check(`${type} is refused`, (await remote.send({ type })).code === 'unknown');
    r = await remote.send({ type: 'blackout' }, 0);
    check('Blackout', r.ok && r.status.dark && r.status.output === 'armed' && (await state()).output_state === 'armed', r);
    for (const type of ['laser_on', 'cue', 'go']) await remote.send({ type, id: 2 });
    check('nothing relights it', (await state()).output_state === 'armed');
    r = await remote.send({ type: 'disarm' });
    check('Disarm', r.ok && (await state()).output_state === 'disarmed', r);
check('GO without a timeline says why', (await remote.send({ type: 'go' })).code === 'timeline');
    await api('/api/timeline/entries', { entries: [{ start_ms: 0, cue_id: 1 }, { start_ms: 60000, cue_id: 5, label: 'Drop', hold: true }] });
    r = await remote.send({ type: 'go' });
    check('GO starts the timeline', r.ok && r.status.timeline && r.status.timeline.state === 'playing' && r.status.timeline.next === 'Drop', r);
    await api('/api/timeline', { action: 'stop' });
    await page.waitForFunction(() => document.getElementById('su_watch_lamp').textContent === 'Connected', null, { timeout: 3000 }).then(() => check('the lamp says connected', true), () => check('the lamp says connected', false));
    const log = (await api('/api/events?since=0')).events.filter(e => e.source === 'remote').map(e => e.message).join('\n');
    check('the log names the watch', /Blackout: Watch remote \(Test phone\)/.test(log) && /\(Test phone\): cue 3/.test(log), log);

    // ---- The console's address is not this one, and this one is not the console.
    check('no console on the watch port', await fetch(`http://127.0.0.1:${WATCH_PORT}/`).then(r => r.status) === 404);
    check('no remote on the console port', await fetch(`${BASE}/remote/v1/status`, { method: 'POST' }).then(r => r.status) >= 400);

    // ---- Blackout time through the listener.
    const ms = [];
    for (let i = 0; i < 100; i++) { const t = performance.now(); await remote.send({ type: 'blackout' }); ms.push(performance.now() - t); }
    ms.sort((a, b) => a - b);
    console.log(`Blackout on this computer: median ${ms[50].toFixed(1)} ms, slowest ${ms[99].toFixed(1)} ms`);
    check('Blackout answers well under 500 ms', ms[95] < 200, ms[95]);

    // ---- A restart keeps the phone and drops old commands.
    const run = remote.run;
    await new Promise(done => { server.on('exit', done); server.kill(); });
    server = engine();
    await up();
    r = await remote.send({ type: 'cue', id: 2 });
    check('a cue for the last run is refused', r.code === 'old_run', r);
    check('a stop for the last run works', (await remote.send({ type: 'blackout' })).ok);
    check('a new run', (await remote.hello()).run !== run && (await remote.send({ type: 'cue', id: 2 })).ok);

    // ---- Remove.
    await until('the page is back', async () => /Test phone/.test(await page.innerText('#suPhones')));
    await page.click('#suPhones button');
    await page.waitForSelector('#askDlg[open]');
    await page.locator('#askDlg button', { hasText: 'Remove' }).click();
    await until('removed', async () => (await state()).inputs.watch.phones.length === 0);
    check('a removed phone is refused', await refused(remote.send({ type: 'blackout' })) === 401);
    await page.click('#su_watch_on');
    await until('off again', async () => (await state()).inputs.watch.status === 'off');
    check('the port is closed', await new Promise(done => { const c = net.connect(WATCH_PORT, '127.0.0.1', () => { c.destroy(); done(false); }); c.on('error', () => done(true)); }));
    check('no page scroll', await page.evaluate(() => document.documentElement.scrollHeight <= innerHeight));
    check('no page errors', !errors.length, errors);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})().catch(e => { console.error(e); process.exit(1); });

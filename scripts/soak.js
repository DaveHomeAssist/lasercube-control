#!/usr/bin/env node
// Simulator soak test (T52). Runs the engine in simulator mode only (it never
// passes --allow-usb) and drives it for a long stretch the way a show would:
// cue changes, ARM / LASER ON / BLACKOUT cycles, clip playback and OSC cues,
// pads that hold library media (two drawings, a sequence and a baked motion),
// and an import and delete in the library every few cycles,
// while a heartbeat runs every 250 ms like the web UI.
//
// It fails if:
//   - the heartbeat watchdog fires while heartbeats are running (a missed beat),
//   - the server's RSS grows by more than SOAK_RSS_GROWTH_MB after warm-up,
//   - its open file descriptor count grows by more than SOAK_FD_GROWTH after warm-up,
//   - a media pad does not play its item, or plays it dark,
//   - any HTTP call fails, or the server exits.
//
// Usage: cargo build && node scripts/soak.js
// Env: SOAK_SECS (default 1800), LC_PORT (default 28785), LC_OSC_PORT (default 29020),
//      SOAK_RSS_GROWTH_MB (default 20), SOAK_FD_GROWTH (default 8).
// Needs Node 18+ (global fetch). macOS / Linux (uses ps and lsof).

const { spawn, execFileSync } = require('child_process');
const dgram = require('dgram');
const fs = require('fs');
const os = require('os');
const path = require('path');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const SECS = Number(process.env.SOAK_SECS || 1800);
const PORT = Number(process.env.LC_PORT || 28785);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 29020);
const RSS_LIMIT_KB = Number(process.env.SOAK_RSS_GROWTH_MB || 20) * 1024;
const FD_LIMIT = Number(process.env.SOAK_FD_GROWTH || 8);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const sleep = ms => new Promise(r => setTimeout(r, ms));

let httpErrors = 0;
async function call(method, url, body) {
  try {
    const res = await fetch(BASE + url, {
      method,
      headers: method === 'POST' ? { 'Content-Type': 'application/json', Origin: BASE } : {},
      body: method === 'POST' ? JSON.stringify(body || {}) : undefined,
    });
    if (!res.ok) throw new Error(`${method} ${url} -> ${res.status}`);
    return await res.json();
  } catch (e) {
    httpErrors++;
    console.error(`  http error: ${e.message}`);
    return null;
  }
}

function sample(pid) {
  const rss = Number(execFileSync('ps', ['-o', 'rss=', '-p', String(pid)]).toString().trim());
  let fds = 0;
  try {
    fds = execFileSync('lsof', ['-n', '-P', '-p', String(pid)]).toString().trim().split('\n').length - 1;
  } catch (e) { fds = -1; }
  return { rss, fds };
}

function oscString(s) {
  const b = Buffer.from(s + '\0');
  const pad = (4 - (b.length % 4)) % 4;
  return Buffer.concat([b, Buffer.alloc(pad)]);
}
const oscCue = n => Buffer.concat([oscString(`/lasercube/cue/${n}`), oscString(',')]);

const SVG = Buffer.from('<svg viewBox="0 0 100 100"><path d="M 10 10 L 90 10 L 90 90 L 10 90 Z" stroke="#00ff00" fill="none"/></svg>').toString('base64');

const b64 = t => Buffer.from(t).toString('base64');
const drawing = d => b64(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><g fill="none" stroke="#00ff66">${d}</g></svg>`);
const RECIPE = { format: 'lasercube-motion', version: 1, duration_s: 2, playback: 'loop', tracks: [
  { target: '*', kind: 'draw_on', from_s: 0, to_s: 1 },
  { target: '*', kind: 'transform', pivot: [0, 0], keys: [{ t: 0, scale: 0.6, rotate_deg: 0, easing: 'linear' }, { t: 2, scale: 1, rotate_deg: 90, easing: 'linear' }] }] };
const MEDIA_PADS = [3, 4, 5, 6];

/// One item of each kind on its own pad.
async function putMedia() {
  const star = n => drawing(`<path d="M50 ${8 + n * 4} L86 80 L14 80 Z"/>`);
  const items = [
    await call('POST', '/api/media', { action: 'import', files: [{ name: 'Ring.svg', data: drawing('<circle cx="50" cy="50" r="40"/>') }] }),
    await call('POST', '/api/media', { action: 'import', files: [1, 2, 3, 4].map(n => ({ name: `star_${n}.svg`, data: star(n) })) }),
    await call('POST', '/api/motion', { action: 'bake', name: 'Soak motion', file: { name: 'm.svg', data: drawing('<rect x="20" y="20" width="60" height="60"/>') }, recipe: RECIPE }),
    await call('POST', '/api/media', { action: 'import', files: [{ name: 'Lines.svg', data: drawing('<path d="M10 50 L90 50 M50 10 L50 90"/>') }] }),
  ];
  for (let i = 0; i < items.length; i++) await call('POST', '/api/cue_media', { cue: MEDIA_PADS[i], media: items[i] && items[i].id });
  return items.map(i => i && i.id);
}

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT),
    '--media-dir', fs.mkdtempSync(path.join(os.tmpdir(), 'lc-media-'))], {
    stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, RUST_LOG: 'warn' },
  });
  let exited = false;
  server.on('exit', code => { exited = true; console.error(`server exited (${code})`); });
  process.on('exit', () => { if (!exited) server.kill('SIGINT'); });
  process.on('SIGINT', () => process.exit(130));
  await sleep(800);
  if (exited) { console.error(`server did not start on ${PORT}`); process.exit(1); }

  const osc = dgram.createSocket('udp4');
  let beating = true;
  let beats = 0;
  (async () => { while (beating) { if (await call('POST', '/api/heartbeat')) beats++; await sleep(250); } })();

  const media = await putMedia();
  let mediaPlays = 0, mediaFails = 0, churn = 0;

  const start = Date.now();
  const end = start + SECS * 1000;
  const samples = [];
  let baseline = null;
  let cycles = 0;
  let lastEventRev = 0;
  let watchdogTrips = 0;
  const watchdogMsgs = [];
  let nextSample = start;

  while (Date.now() < end && !exited) {
    // One show cycle: pick a cue, go live, hold, change cue by OSC, play a clip, black out.
    const cue = 1 + (cycles % 9);
    await call('POST', '/api/cue', { id: cue });
    await call('POST', '/api/arm_step');
    await call('POST', '/api/laser_on');
    await sleep(1500);
    osc.send(oscCue(1 + ((cycles + 4) % 9)), OSC_PORT, '127.0.0.1');
    await sleep(1000);
    if (cycles % 5 === 0) {
      await call('POST', '/api/clip', { action: 'load', files: [{ name: `soak_${cycles}.svg`, data: SVG }] });
      await call('POST', '/api/clip', { action: 'play' });
      await sleep(1000);
    }
    // A media pad, fired while the laser is on.
    const slot = cycles % MEDIA_PADS.length;
    await call('POST', '/api/cue', { id: MEDIA_PADS[slot] });
    await sleep(1100);
    const st = await call('GET', '/api/state');
    const lit = st ? st.preview.filter(p => p.lit).length : 0;
    if (st && st.output_state === 'laser_on' && st.media.playing && st.media.playing.id === media[slot] && lit > 0) mediaPlays++;
    else { mediaFails++; console.error(`  media pad ${MEDIA_PADS[slot]}: ${st && st.output_state}, playing ${st && JSON.stringify(st.media.playing)}, ${lit} lit`); }
    await call('POST', '/api/disarm');
    if (cycles % 3 === 0) {
      const extra = await call('POST', '/api/media', { action: 'import', files: [{ name: `extra_${cycles}.svg`, data: drawing(`<circle cx="50" cy="50" r="${10 + (cycles % 300) / 10}"/>`) }] });
      if (extra) { await call('POST', '/api/media', { action: 'delete', id: extra.id }); churn++; }
    }
    await sleep(300);
    cycles++;

    const ev = await call('GET', `/api/events?since=${lastEventRev}`);
    if (ev) {
      lastEventRev = ev.rev;
      for (const e of ev.events || []) {
        if (e.source === 'watchdog') { watchdogTrips++; watchdogMsgs.push(e.message || JSON.stringify(e)); }
      }
    }
    if (st && st.watchdog_ok === false) watchdogMsgs.push(`state watchdog_ok=false at cycle ${cycles}`);

    if (Date.now() >= nextSample) {
      const s = sample(server.pid);
      const t = Math.round((Date.now() - start) / 1000);
      samples.push({ t, ...s });
      // Baseline after a 60 s warm-up (allocator and caches settle).
      if (!baseline && t >= 60) baseline = { t, ...s };
      console.log(`t=${t}s cycles=${cycles} beats=${beats} rss=${(s.rss / 1024).toFixed(1)}MB fds=${s.fds} watchdog=${watchdogTrips} httpErr=${httpErrors}`);
      nextSample += 30000;
    }
  }

  // Detector self-check: stop the heartbeats while LASER ON and confirm the
  // watchdog fires, so "0 trips" above means something.
  await call('POST', '/api/arm_step');
  await call('POST', '/api/laser_on');
  beating = false;
  await sleep(2500);
  let selfCheck = false;
  const evEnd = await call('GET', `/api/events?since=${lastEventRev}`);
  const stEnd = await call('GET', '/api/state');
  if (evEnd) selfCheck = (evEnd.events || []).some(e => e.source === 'watchdog');
  selfCheck = selfCheck && stEnd && stEnd.output_state === 'disarmed';
  osc.close();
  const last = exited ? null : sample(server.pid);
  const base = baseline || samples[0];
  const rssGrowth = last && base ? last.rss - base.rss : NaN;
  const fdGrowth = last && base ? last.fds - base.fds : NaN;
  const results = [
    ['Server stayed up', !exited, exited ? 'exited' : 'running'],
    ['No HTTP errors', httpErrors === 0, `${httpErrors} errors`],
    ['Watchdog self-check: stopping heartbeats while LASER ON disarms', selfCheck, selfCheck ? 'disarmed with a watchdog event' : 'no watchdog event'],
    ['No heartbeat watchdog trips while beating', watchdogTrips === 0, watchdogMsgs.slice(0, 3).join(' | ') || '0 trips'],
    ['Every media pad played its own item with light', mediaFails === 0 && mediaPlays > 0, `${mediaPlays} plays, ${mediaFails} failures, ${churn} imports and deletes`],
    [`RSS growth after warm-up <= ${RSS_LIMIT_KB / 1024} MB`, rssGrowth <= RSS_LIMIT_KB, `${(rssGrowth / 1024).toFixed(2)} MB (${(base.rss / 1024).toFixed(1)} -> ${(last ? last.rss / 1024 : NaN).toFixed(1)} MB)`],
    [`Open fds growth after warm-up <= ${FD_LIMIT}`, fdGrowth <= FD_LIMIT, `${fdGrowth} (${base.fds} -> ${last ? last.fds : '?'})`],
  ];
  console.log(`\nSoak ${SECS}s: ${cycles} show cycles, ${beats} heartbeats`);
  for (const [name, ok, detail] of results) console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}  (${detail})`);
  const ok = results.every(r => r[1]);
  console.log(ok ? '\nSOAK PASSED' : '\nSOAK FAILED');
  server.kill('SIGINT');
  await sleep(300);
  process.exit(ok ? 0 : 1);
})();

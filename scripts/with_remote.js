#!/usr/bin/env node
// Run a command beside a simulator engine whose watch remote is on, with the
// text of a fresh QR code in LC_QR. With LC_CONSOLE=1 it also stands in for an
// open console page, whose heartbeat keeps the simulated laser on.
// Usage: node scripts/with_remote.js <engine binary> <command> [args]
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const PORT = Number(process.env.LC_PORT || 31600), BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-with-remote-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
const post = async (p, body) => {
  const r = await fetch(BASE + p, { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) });
  const v = await r.json();
  if (!r.ok) throw new Error(v.error);
  return v;
};
(async () => {
  const [bin, cmd, ...args] = process.argv.slice(2);
  const engine = spawn(bin, ['serve', '--port', String(PORT), '--osc-port', '0', '--media-dir', path.join(dir, 'media')], { stdio: 'ignore', env: { ...process.env, LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let code = 1, beat;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch (_) { await sleep(100); } }
    await post('/api/inputs', { input: 'watch', enabled: true, network: '127.0.0.1', port: PORT + 1 });
    const { qr } = await post('/api/remote', { action: 'pair' });
    if (process.env.LC_CONSOLE) beat = setInterval(() => post('/api/heartbeat', {}).catch(() => {}), 250);
    code = await new Promise(done => spawn(cmd, args, { stdio: 'inherit', env: { ...process.env, LC_QR: qr, LC_BASE: BASE } }).on('exit', c => done(c ?? 1)));
  } finally {
    clearInterval(beat);
    engine.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  process.exit(code);
})().catch(e => { console.error(e.message); process.exit(1); });

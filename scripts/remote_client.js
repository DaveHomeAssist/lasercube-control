#!/usr/bin/env node
// A watch remote without a watch: pairs and sends commands over the real
// protocol (docs/specs/watch-remote-v1.md, section 7).
//
// Usage:
//   node scripts/remote_client.js pair '<text of the QR code>' phone.json
//   node scripts/remote_client.js phone.json status | hello | blackout | disarm | go | cue 3 | level 0.4
//   node scripts/remote_client.js phone.json time 200     (Blackout round trips)
// phone.json holds the key, so keep it out of the repo.
const crypto = require('crypto');
const fs = require('fs');
const http = require('http');

const sign = (key, ...parts) => crypto.createHmac('sha256', key).update(['laserlive-remote-1', ...parts].join('\n')).digest('hex');
const nonce = () => crypto.randomBytes(8).toString('hex');

function post(host, port, path, body, signature) {
  return new Promise((resolve, reject) => {
    const r = http.request({ host, port, path, method: 'POST', agent: false, timeout: 3000, headers: { 'Content-Length': Buffer.byteLength(body), 'X-Laser-Signature': signature } }, res => {
      const got = [];
      res.on('data', d => got.push(d));
      res.on('end', () => resolve({ code: res.statusCode, signature: res.headers['x-laser-signature'], body: Buffer.concat(got).toString() }));
    });
    r.on('timeout', () => r.destroy(new Error('No answer')));
    r.on('error', reject);
    r.end(body);
  });
}

async function signed(host, port, path, key, message) {
  const body = JSON.stringify(message), sig = sign(key, 'request', path, body);
  const r = await post(host, port, path, body, sig);
  if (r.code !== 200) throw Object.assign(new Error(`Refused (${r.code}): ${r.body}`), { code: r.code });
  if (r.signature !== sign(key, 'answer', sig, r.body)) throw new Error('The answer is not from the paired computer');
  return JSON.parse(r.body);
}

async function pair(qr, name) {
  const q = new URL(qr).searchParams, secret = Buffer.from(q.get('s'), 'hex'), n = nonce();
  const phone = { host: q.get('h'), port: Number(q.get('p')) };
  const a = await signed(phone.host, phone.port, '/remote/v1/pair', secret, { v: 1, name, nonce: n });
  return { ...phone, device: a.device, computer: a.computer, key: sign(secret, 'device key', a.device, n, a.salt) };
}

class Remote {
  constructor(phone) { this.phone = phone; this.key = Buffer.from(phone.key, 'hex'); }
  ask(what, more = {}) { return signed(this.phone.host, this.phone.port, `/remote/v1/${what}`, this.key, { v: 1, device: this.phone.device, nonce: nonce(), ...more }); }
  async hello() {
    const h = await this.ask('hello');
    this.run = h.run; this.seq = h.seq; this.ahead = h.status.now - performance.now();
    return h;
  }
  now() { return Math.max(0, Math.round(performance.now() + this.ahead)); }
  async send(cmd, at) {
    if (!this.run) await this.hello();
    return this.ask('command', { run: this.run, seq: ++this.seq, at: at === undefined ? this.now() : at, cmd });
  }
}
module.exports = { sign, pair, Remote };

if (require.main === module) (async () => {
  const [a, b, c] = process.argv.slice(2);
  if (a === 'pair') {
    fs.writeFileSync(c, JSON.stringify(await pair(b, 'Test client')), { mode: 0o600 });
    console.log(`Paired. Saved ${c}`);
    return;
  }
  const remote = new Remote(JSON.parse(fs.readFileSync(a)));
  if (b === 'time') {
    await remote.hello();
    const ms = [];
    for (let i = 0; i < Number(c || 200); i++) { const t = performance.now(); await remote.send({ type: 'blackout' }); ms.push(performance.now() - t); }
    ms.sort((x, y) => x - y);
    console.log(`${ms.length} Blackouts: median ${ms[ms.length >> 1].toFixed(1)} ms, 95% ${ms[Math.floor(ms.length * 0.95)].toFixed(1)} ms, slowest ${ms.at(-1).toFixed(1)} ms`);
    return;
  }
  const out = b === 'status' || b === 'hello' ? await remote.ask(b) : await remote.send(b === 'cue' ? { type: b, id: Number(c) } : b === 'level' ? { type: b, value: Number(c) } : { type: b });
  console.log(JSON.stringify(out, null, 2));
})().catch(e => { console.error(e.message); process.exit(1); });

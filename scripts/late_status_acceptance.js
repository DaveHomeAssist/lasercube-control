#!/usr/bin/env node
// Status answers that arrive late or out of order, against the simulator. An
// answer from before the light went on must not take the lit state off the page,
// and DMX or MIDI must not change the output without the question. Every delay
// is held and released here, so nothing depends on how fast the machine is.
// Usage: node scripts/late_status_acceptance.js <engine binary>
const { spawn } = require('child_process');
const dgram = require('dgram');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const BIN = process.argv[2] || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 31600);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 31610);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-late-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL ${name}${got === undefined ? '' : ` (got ${JSON.stringify(got)})`}`); }
}
const engine = async (p, body) => (await fetch(BASE + p, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();
const gate = () => { let open; const p = new Promise(r => { open = r; }); return { p, open }; };

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser;
  try {
    for (let i = 0; i < 80; i++) { try { await fetch(BASE + '/api/state'); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(5000);
    const errors = [], posts = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('request', r => { if (r.method() === 'POST') posts.push(r.url().slice(BASE.length)); });
    await page.goto(BASE);
    await page.waitForFunction(() => window.LCSetup && document.body.dataset.state === 'disarmed');
    // Every state the page shows, in order, however briefly.
    await page.evaluate(() => { window.__seen = []; new MutationObserver(() => window.__seen.push(document.body.dataset.state)).observe(document.body, { attributes: true, attributeFilter: ['data-state'] }); });

    const shows = (s, ms = 3000) => page.waitForFunction(s => document.body.dataset.state === s, s, { timeout: ms }).then(() => true, () => false);
    const truth = async () => (await engine('/api/state')).output_state;
    const dmx = async () => (await engine('/api/inputs')).settings.dmx.enabled;
    const asked = () => page.waitForSelector('#askDlg[open]', { timeout: 1500 }).then(() => true, () => false);
    const answer = v => page.click(`#askBtns [data-v="${v}"]`);
    // One handler for every hold, each taking only the next request to its address.
    // The DMX page also reads its settings all the time, and a read caught in
    // place of the change would let the change through early.
    let holds = [], silent = false;
    const isRead = (r, url) => url === '/api/inputs' && r.request().method() === 'GET';
    await page.route('**/api/**', async r => {
      const url = new URL(r.request().url()).pathname, i = isRead(r, url) ? -1 : holds.findIndex(h => h.url === url);
      if (i >= 0) return holds.splice(i, 1)[0].take(r);
      if (silent && url === '/api/state') return r.abort();
      return r.continue().catch(() => {}); // the page may have closed
    });
    // The engine answers the next request to `url` now; the page gets it on
    // open(), which says whether it got there.
    const holdAnswer = url => {
      const caught = gate(), g = gate(), done = gate();
      holds.push({ url, take: async r => {
        const res = await r.fetch(), body = await res.text();
        caught.open(JSON.parse(body));
        await g.p;
        const got = page.waitForEvent('requestfinished', { predicate: q => q === r.request(), timeout: 1000 }).then(() => true, () => false);
        done.open(await r.fulfill({ response: res, body }).then(() => got, () => false));
      } });
      return { caught: caught.p, open: () => { g.open(); return done.p; } };
    };
    // The next request to `url` does not reach the engine until open().
    const holdRequest = url => {
      const caught = gate(), g = gate();
      holds.push({ url, take: async r => { caught.open(); await g.p; await r.continue().catch(() => {}); } });
      return { caught: caught.p, open: g.open };
    };
    // From outside the page. Opening the DMX page reads the settings again.
    const setDmx = async on => {
      await engine('/api/inputs', { input: 'dmx', enabled: on });
      await page.evaluate(() => window.LCSetup.open('dmx'));
      await page.waitForFunction(v => document.getElementById('su_dmx_on').getAttribute('aria-checked') === v, String(on));
    };
    const armed = async () => {
      holds = []; silent = false;
      await engine('/api/disarm', {});
      await setDmx(false);
      await shows('disarmed');
      await engine('/api/arm_step', {});
      if (!await shows('armed')) throw new Error('the page never showed armed');
      await page.waitForFunction(() => !document.getElementById('btnLaserOn').disabled);
      await page.evaluate(() => { window.__seen = window.__seen || []; window.__seen.length = 0; });
    };
    const cleared = () => page.evaluate(() => { const i = window.__seen.indexOf('laser_on'); return i >= 0 && window.__seen.slice(i).some(s => s !== 'laser_on'); });
    // The DMX switch must ask, change nothing on Cancel, and keep the light as it was.
    const dmxAsks = async name => {
      const from = posts.length;
      await page.click('#su_dmx_on');
      const q = await asked();
      check(`${name}: DMX asks first`, q && /goes dark until the desk sends/.test(await page.innerText('#askDlg')));
      check(`${name}: nothing was sent before the answer`, !posts.slice(from).includes('/api/inputs') && !await dmx(), posts.slice(from));
      if (q) await answer('no');
      check(`${name}: Cancel leaves DMX off`, !await dmx());
    };
    await page.click('[data-input-lamp="dmx"]');
    await page.waitForSelector('#su_dmx_on', { state: 'visible' });

    // ---- A poll answered before Laser on arrives after it.
    await armed();
    let poll = holdAnswer('/api/state');
    check('the held poll says armed', (await poll.caught).output_state === 'armed');
    await page.click('#btnLaserOn');
    check('the page shows the laser on', await shows('laser_on'));
    check('delayed poll: it reached the page', await poll.open());
    await dmxAsks('delayed poll');
    await sleep(200);
    check('delayed poll: the lit state never left the page', !await cleared(), await page.evaluate(() => window.__seen));

    // ---- A poll sent after Laser on overtakes it at the engine, and arrives last.
    await armed();
    let on = holdRequest('/api/laser_on');
    await page.click('#btnLaserOn');
    await on.caught;
    poll = holdAnswer('/api/state');
    check('the overtaking poll says armed', (await poll.caught).output_state === 'armed');
    on.open();
    check('the page shows the laser on again', await shows('laser_on'));
    check('overtaking poll: it reached the page', await poll.open());
    await dmxAsks('overtaking poll');
    await sleep(200);
    check('overtaking poll: the lit state never left the page', !await cleared(), await page.evaluate(() => window.__seen));

    // ---- The answer to another button, from before the light, arrives after it.
    await armed();
    const cue = holdAnswer('/api/cue');
    await page.evaluate(() => document.getElementById('cue-1').click()); // Setup may lie over the pads
    check('the held cue answer says armed', (await cue.caught).output_state === 'armed');
    await page.click('#btnLaserOn');
    await shows('laser_on');
    check('late cue answer: it reached the page', await cue.open());
    await sleep(200);
    check('late cue answer: the lit state never left the page', !await cleared(), await page.evaluate(() => window.__seen));
    await dmxAsks('late cue answer');

    // ---- The engine is lit and the page has not heard yet (CI run 52263588896).
    await armed();
    poll = holdAnswer('/api/state');
    await poll.caught;
    let reply = holdAnswer('/api/laser_on');
    await page.click('#btnLaserOn');
    check('the engine is lit', (await reply.caught).output_state === 'laser_on');
    check('the page still shows armed', await page.evaluate(() => document.body.dataset.state) === 'armed');
    await dmxAsks('page behind the engine');
    await reply.open();
    await poll.open();
    check('the page catches up', await shows('laser_on'));

    // ---- Laser on was pressed and has not reached the engine.
    await armed();
    on = holdRequest('/api/laser_on');
    await page.click('#btnLaserOn');
    await on.caught;
    await dmxAsks('Laser on still on its way');
    on.open();
    check('Laser on still lands', await shows('laser_on'));

    // ---- Lit from another window: this page never sent it.
    await armed();
    poll = holdAnswer('/api/state');
    await poll.caught;
    await engine('/api/laser_on', {});
    await dmxAsks('lit from another window');
    await poll.open();
    // Turning DMX off raises the level, so that question must not be skipped either.
    await armed();
    await setDmx(true);
    poll = holdAnswer('/api/state');
    await poll.caught;
    await engine('/api/laser_on', {});
    await page.click('#su_dmx_on');
    check('DMX off asks while the page is behind', await asked() && /This raises it to/.test(await page.innerText('#askDlg')));
    await answer('no');
    check('Cancel leaves DMX on', await dmx());
    await poll.open();

    // ---- No status answer: nothing is sent.
    await armed();
    silent = true;
    const from = posts.length;
    await page.click('#su_dmx_on');
    check('no status: the page says nothing was sent', await page.waitForFunction(() => { const t = document.getElementById('suToast'); return !t.hidden && /Nothing was sent/.test(t.textContent); }).then(() => true, () => false));
    check('no status: DMX stays off', !posts.slice(from).includes('/api/inputs') && !await dmx());

    // ---- T288: the light or the level changes after the check, or after the answer.
    silent = false;
    const body = () => page.innerText('#askDlg');
    const until = async f => { for (let i = 0; i < 60; i++) { if (await f()) return true; await sleep(50); } return false; };
    const closed = () => page.waitForSelector('#askDlg', { state: 'hidden', timeout: 1500 }).then(() => true, () => false);
    const dimmer = async v => engine('/api/config', { safety: { ...(await engine('/api/config')).safety, brightness_cap: v } });
    const answerIfAsked = async v => { if (await page.isVisible('#askDlg')) await answer(v); };
    const lightOn = async () => { await engine('/api/laser_on', {}); if (await truth() !== 'laser_on') throw new Error('the engine is not lit'); };
    const sent = [];
    page.on('request', r => { if (r.method() === 'POST' && r.url().endsWith('/api/inputs')) sent.push(r.postDataJSON()); });

    // The heartbeat comes from here too: late on a slow machine, it would disarm.
    const beat = setInterval(() => engine('/api/heartbeat', {}).catch(() => {}), 250);
    await armed();
    let change = holdRequest('/api/inputs');
    await page.click('#su_dmx_on');
    await change.caught;
    check('dark at the check: nobody was asked', !await page.isVisible('#askDlg'));
    await lightOn();
    change.open();
    check('light on before DMX on lands: it asks', await asked() && /goes dark until the desk sends/.test(await body()));
    check('light on before DMX on lands: nothing changed', !await dmx() && await truth() === 'laser_on');
    await answerIfAsked('no');
    check('light on before DMX on lands: Cancel leaves DMX off', await closed() && !await dmx());
    await page.click('#su_dmx_on');
    await asked();
    await answerIfAsked('go');
    check('an answer still turns DMX on', await until(dmx) && !await page.isVisible('#askDlg'));

    await armed();
    await setDmx(true);
    change = holdRequest('/api/inputs');
    await page.click('#su_dmx_on');
    await change.caught;
    await lightOn();
    change.open();
    check('light on before DMX off lands: it asks', await asked() && /holds output at 0%\. This raises it to 10%/.test(await body()));
    check('light on before DMX off lands: nothing changed', await dmx());
    await page.click('#btnBlackout');
    check('Blackout works behind that question', await until(async () => await truth() === 'armed'));
    await answerIfAsked('no');
    await closed();

    // The answer is for 10%, and the dimmer moves while the question is open.
    await setDmx(true);
    await lightOn();
    await page.click('#su_dmx_on');
    check('the first question says 10%', await asked() && /raises it to 10%/.test(await body()));
    await dimmer(0.4);
    await answerIfAsked('go');
    check('an old answer is asked again with the new level', await page.waitForFunction(() => document.getElementById('askDlg').open && /raises it to 40%/.test(document.getElementById('askDlg').textContent), null, { timeout: 2000 }).then(() => true, () => false));
    check('an old answer changes nothing', await dmx());
    // The same while the change is on its way.
    if (await page.isVisible('#askDlg')) {
      change = holdRequest('/api/inputs');
      await answerIfAsked('go');
      await change.caught;
      await dimmer(0.6);
      change.open();
      check('a level change on the way is asked about', await page.waitForFunction(() => /raises it to 60%/.test(document.getElementById('askDlg').textContent), null, { timeout: 2000 }).then(() => true, () => false) && await dmx(), await truth());
      await answerIfAsked('go');
      check('a fresh answer turns DMX off', await until(async () => !await dmx()) && await closed());
      check('each answer was sent once', JSON.stringify(sent.slice(-3).map(s => Math.round(s.approved?.raise?.to * 100))) === '[10,40,60]', sent.slice(-3));
    }
    await dimmer(0.1);
    await answerIfAsked('no');
    // A question asked right after an answer stays: the browser reports the
    // close of the one before late, and that must not cancel it.
    check('a question right after an answer stays open', await page.evaluate(async () => {
      const buttons = [{ label: 'Go', value: 'go' }, { label: 'Cancel', value: 'no' }];
      const press = v => document.querySelector(`#askBtns [data-v="${v}"]`).click();
      const first = ask('First?', '', buttons);
      press('go');
      await first;
      let early = null;
      const second = ask('Second?', '', buttons).then(v => { early = v; });
      await new Promise(r => setTimeout(r, 200));
      const stayed = document.getElementById('askDlg').open && early === null;
      if (stayed) press('no');
      await second;
      return stayed && early === 'no';
    }));

    // Blackout first, and the light is back before the change lands.
    await armed();
    await setDmx(true);
    await lightOn();
    await page.click('#su_dmx_on');
    await asked();
    change = holdRequest('/api/inputs');
    await answerIfAsked('dark');
    await change.caught;
    await lightOn();
    change.open();
    check('Blackout first, then lit again: it asks', await asked() && await dmx());
    await answerIfAsked('no');

    // DMX was turned on elsewhere, so this page believes Apply changes nothing lit.
    await armed();
    await page.fill('#su_dmx_uni', '7');
    await engine('/api/inputs', { input: 'dmx', enabled: true });
    await lightOn();
    await page.click('#su_dmx_apply');
    check('Apply on settings changed elsewhere asks', await asked() && (await engine('/api/inputs')).settings.dmx.universe !== 7);
    await answerIfAsked('no');
    await page.evaluate(() => document.getElementById('su_dmx_revert').click());

    // ---- T288: sending a change again after an error.
    // The switch: every press looks again, so this path had no fault.
    await armed();
    holds.push({ url: '/api/inputs', take: r => r.abort() });
    await page.click('#su_dmx_on');
    check('a lost change says so', await page.waitForFunction(() => /may not have been made/.test(document.getElementById('su_dmx_note').textContent), null, { timeout: 2000 }).then(() => true, () => false));
    await lightOn();
    let before = sent.length;
    await sleep(300);
    check('the page does not send it again by itself', sent.length === before && !await dmx());
    await page.click('#su_dmx_on');
    check('the switch after an error asks', await asked() && sent.length === before);
    await answerIfAsked('no');
    // Try again, on the error notice: it sent the change without looking.
    await engine('/api/blackout', {});
    await armed();
    const port = dgram.createSocket('udp4');
    await new Promise(done => { port.once('error', done); port.bind(6454, '0.0.0.0', done); }); // taken by another program is as good
    await engine('/api/inputs', { input: 'dmx', enabled: true });
    await page.reload();
    await page.waitForFunction(() => window.LCSetup && document.body.dataset.state === 'armed');
    await page.evaluate(() => window.LCSetup.open('dmx'));
    await page.waitForSelector('#su_dmx_note button', { state: 'visible' });
    try { port.close(); } catch (_) { /* it never opened */ }
    await lightOn();
    before = sent.length;
    await page.click('#su_dmx_note button');
    check('Try again asks while the laser is on', await asked() && /goes dark until the desk sends/.test(await body()));
    check('Try again sends nothing before the answer', sent.length === before && !await dmx());
    await answerIfAsked('go');
    check('Try again still works', await until(dmx));

    clearInterval(beat);

    // ---- The interlocks still act at once, and the lit state does not stick.
    for (const [btn, want] of [['#btnBlackout', 'armed'], ['#btnDisarm', 'disarmed']]) {
      await armed();
      await page.click('#btnLaserOn');
      await shows('laser_on');
      poll = holdRequest('/api/state'); // no poll helps: only the stop's own answer can
      await poll.caught;
      await page.click(btn);
      check(`${btn} shows ${want} from its own answer`, await shows(want, 800) && await truth() === want);
      poll.open();
      await sleep(150);
      check(`${btn} is not undone by a poll`, await page.evaluate(() => document.body.dataset.state) === want);
    }
    // Blackout crosses a Laser on answer: the page may say lit until the next poll, never the other way.
    await armed();
    reply = holdAnswer('/api/laser_on');
    await page.click('#btnLaserOn');
    await reply.caught;
    const stop = holdAnswer('/api/blackout');
    await page.click('#btnBlackout');
    check('Blackout lands while Laser on is unanswered', (await stop.caught).output_state === 'armed' && await truth() === 'armed');
    await reply.open();
    await stop.open();
    check('crossed answers settle on armed', await shows('armed') && await truth() === 'armed');
    await sleep(200);
    check('and stay there, with no stop warning left', await page.evaluate(() => document.body.dataset.state === 'armed' && document.getElementById('linkWarn').hidden));
    // Dark from elsewhere reaches the page.
    await page.click('#btnLaserOn');
    await shows('laser_on');
    await engine('/api/blackout', {});
    check('a Blackout from elsewhere shows', await shows('armed'));
    await page.click('#su_dmx_on');
    for (let i = 0; i < 40 && !await dmx(); i++) await sleep(50);
    check('armed only: DMX goes on without a question', await dmx() && !await page.isVisible('#askDlg'));
    check('no page errors', errors.length === 0, errors);
  } catch (e) {
    failed++;
    console.log(`FAIL stopped: ${e.message.split('\n')[0]} ${(e.stack.match(/late_status_acceptance\.js:\d+/) || [''])[0]}`);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

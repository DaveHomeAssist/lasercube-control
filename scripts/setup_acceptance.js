#!/usr/bin/env node
// Setup and the Inputs pages (T265, menu system spec sections 6 and 7), against
// the simulator: every lamp state, live Art-Net and OSC on this computer, the
// questions asked while the laser is on, MIDI learn, and Blackout with Setup
// open. MIDI has no loopback on a CI machine, so its engine replies are faked
// here; the Rust tests in src/inputs.rs cover the real ones.
// Usage: node scripts/setup_acceptance.js <engine binary>
const { spawn } = require('child_process');
const dgram = require('dgram');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');

const BIN = process.argv[2] || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const PORT = Number(process.env.LC_PORT || 31400);
const OSC_PORT = Number(process.env.LC_OSC_PORT || 31410);
const BASE = `http://127.0.0.1:${PORT}`;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-setup-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
let passed = 0, failed = 0;
function check(name, ok, got) {
  if (ok) passed++; else { failed++; console.log(`FAIL ${name}${got === undefined ? '' : ` (got ${JSON.stringify(got)})`}`); }
}
const api = async (p, body) => (await fetch(BASE + p, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json', Origin: BASE }, body: JSON.stringify(body) })).json();

const udp = dgram.createSocket('udp4');
const artnet = ch => {
  const h = Buffer.from('Art-Net\0\0\x50\0\x0e\x01\0\0\0\x02\0', 'latin1'), d = Buffer.alloc(512);
  Object.entries(ch).forEach(([k, v]) => { d[k - 1] = v; });
  return Buffer.concat([h, d]);
};
const pad = b => Buffer.concat([b, Buffer.alloc(4 - (b.length % 4))]);
const osc = a => Buffer.concat([pad(Buffer.from(a)), pad(Buffer.from(','))]);

(async () => {
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', path.join(dir, 'media')],
    { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn', LASERCUBE_INPUTS_FILE: path.join(dir, 'inputs.json') } });
  let browser, desk = null;
  const stopDesk = () => { clearInterval(desk); desk = null; };
  const startDesk = ch => { stopDesk(); desk = setInterval(() => udp.send(artnet(ch), 6454, '127.0.0.1'), 25); };
  try {
    for (let i = 0; i < 80; i++) { try { await fetch(BASE + '/api/state'); break; } catch (_) { await sleep(100); } }
    browser = await playwright[process.env.LC_BROWSER || 'chromium'].launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const errors = [], posts = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('request', r => { if (r.method() === 'POST') posts.push(r.url().slice(BASE.length)); });

    // Fake only what a test sets: state.inputs parts, and MIDI replies.
    let fake = {}, midi = null, midiCalls = [];
    await page.route('**/api/state', async route => {
      try {
        const r = await route.fetch(), v = await r.json();
        for (const k of Object.keys(fake)) Object.assign(v.inputs[k], fake[k]);
        if (midi) Object.assign(v.inputs.midi, midi);
        await route.fulfill({ response: r, json: v });
      } catch (_) { /* page closed */ }
    });
    await page.goto(BASE);
    await page.waitForFunction(() => window.LCSetup && document.querySelector('[data-input-lamp="osc"] .hw-lamp').dataset.l === 'wait');
    await page.evaluate(() => { window.__outputClicks = 0; addEventListener('click', e => { if (e.target.closest('#btnArm, #btnLaserOn')) window.__outputClicks++; }, true); });
    const state = () => api('/api/state');
    const until = async (name, f) => { let v; for (let i = 0; i < 100; i++) { v = await f(); if (v) break; await sleep(60); } check(name, !!v); };
    const txt = sel => page.locator(sel).innerText();
    // A poll answered before a Blackout can reach the page after it. The page then
    // says lit until the next poll, and a click that started just before is lost.
    // Two more polls: the second went out after the first had arrived.
    const settled = async () => { for (let i = 0; i < 2; i++) await page.waitForResponse(r => r.url().endsWith('/api/state')); await page.waitForFunction(() => document.body.dataset.state === 'armed' && !document.getElementById('btnLaserOn').disabled); };
    const live = async () => { await page.click('#btnArm'); await until('armed', async () => (await state()).output_state === 'armed'); await page.click('#btnLaserOn'); await until('laser on', async () => (await state()).output_state === 'laser_on'); await page.waitForFunction(() => document.body.dataset.state === 'laser_on'); }; // the page asks by what it knows, which can lag the engine
    const asks = async (name, words) => { await page.waitForSelector('#askDlg[open]', { timeout: 3000 }).then(() => check(name, true), () => check(name, false)); check(`${name}: words`, words.test(await txt('#askDlg')), await txt('#askDlg')); };

    // ---- Open from the status bar: no mode or output change.
    await page.click('[data-input-lamp="dmx"]');
    check('a lamp opens its page', await page.isVisible('[data-for="dmx"]'));
    let s = await state();
    check('opening Setup changes nothing', s.output_state === 'disarmed' && s.op_mode === 'show', [s.output_state, s.op_mode]);
    check('focus moves to the page', await page.evaluate(() => document.activeElement.textContent) === 'DMX');
    const clear = () => page.evaluate(() => ['btnArm', 'btnLaserOn', 'btnDisarm', 'btnBlackout'].filter(id => {
      const b = document.getElementById(id), r = b.getBoundingClientRect(), e = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      return !(e && b.contains(e));
    }));
    check('the output bar is not covered', (await clear()).length === 0, await clear());

    // ---- Path optimizer (T186): off, and a live setting like the others.
    await page.click('.setup nav [data-page="diag"]');
    check('path optimizer starts off', !(await page.isChecked('#pathOpt')) && (await state()).safety.path_optimizer === false);
    await live();
    await page.click('.setup nav [data-page="diag"]');
    const drawn = (await state()).point_count;
    await page.check('#pathOpt');
    await until('path optimizer turns on and the frame changes', async () => { const v = await state(); return v.safety.path_optimizer && v.point_count !== drawn && v.output_state === 'laser_on'; });
    check('path optimizer: no flicker note for a built-in cue', await page.isHidden('#pathOptDense'));
    if (process.env.SHOT_DIR) await page.screenshot({ path: path.join(process.env.SHOT_DIR, 'path-optimizer.png') });
    await page.uncheck('#pathOpt');
    await until('path optimizer turns off and the frame is as before', async () => { const v = await state(); return !v.safety.path_optimizer && v.point_count === drawn && v.output_state === 'laser_on'; });
    await api('/api/disarm', {});
    await until('disarmed again', async () => (await state()).output_state === 'disarmed');
    await page.waitForFunction(() => document.body.dataset.state === 'disarmed');

    // ---- Every lamp state (C1): word and shape.
    const LAMPS = {
      osc: [['off', 'off', 'Off'], ['listening', 'wait', 'Listening'], ['receiving', 'ok', 'Receiving'], ['error', 'err', 'Port in use']],
      dmx: [['off', 'off', 'Off'], ['waiting', 'wait', 'Waiting for signal'], ['receiving', 'ok', 'Receiving'], ['lost', 'warn', 'Signal lost'], ['two_senders', 'warn', 'Two senders'], ['error', 'err', 'Port in use']],
      midi: [['off', 'off', 'Off'], ['waiting', 'wait', 'Waiting for device'], ['idle', 'wait', 'Connected, idle'], ['receiving', 'ok', 'Receiving'], ['unplugged', 'warn', 'Device unplugged'], ['error', 'err', 'Cannot open device']],
    };
    const looks = {};
    for (const [n, rows] of Object.entries(LAMPS)) {
      await page.click(`.setup nav [data-page="${n}"]`);
      for (const [status, l, word] of rows) {
        fake = { [n]: { status, error: status === 'error' ? 'Port 1 is in use by another program on this computer' : null } };
        const ok = await page.waitForFunction(([n, l, word]) => {
          const a = document.querySelector(`[data-input-lamp="${n}"] .hw-lamp`), b = document.getElementById(`su_${n}_lamp`);
          return a.dataset.l === l && b.dataset.l === l && b.textContent === word;
        }, [n, l, word], { timeout: 3000 }).catch(() => null);
        check(`${n} lamp: ${word}`, !!ok, await page.evaluate(n => document.getElementById(`su_${n}_lamp`).textContent, n));
        looks[l] = await page.evaluate(n => { const c = getComputedStyle(document.querySelector(`[data-input-lamp="${n}"] .hw-lamp`), '::before'); return [c.borderRadius, c.transform, c.backgroundImage === 'none'].join('|'); }, n);
        if (status === 'error') check(`${n} error says why and offers another try`, await page.isVisible(`#su_${n}_note button`) && /in use/.test(await txt(`#su_${n}_note`)));
      }
    }
    fake = {};
    check('lamp states differ by shape, not only color', looks.ok !== looks.warn && looks.warn !== looks.err && looks.ok !== looks.err && looks.wait !== looks.ok, looks);

    // ---- DMX form: a draft does nothing until Apply.
    await page.click('.setup nav [data-page="dmx"]');
    await page.fill('#su_dmx_uni', '40000');
    check('a bad universe names the range', /0 to 32767/.test(await txt('#su_dmx_hint')) && await page.isDisabled('#su_dmx_apply'));
    await page.fill('#su_dmx_uni', '0');
    await page.fill('#su_dmx_addr', '498');
    check('a bad address names the range', /1 to 497/.test(await txt('#su_dmx_hint')) && await page.isDisabled('#su_dmx_apply'));
    await page.fill('#su_dmx_addr', '7');
    await sleep(300);
    check('a draft survives state updates', await page.inputValue('#su_dmx_addr') === '7');
    check('a draft is not applied', (await api('/api/inputs')).settings.dmx.start_address === 1);
    await page.click('#su_dmx_revert');
    check('Revert restores', await page.inputValue('#su_dmx_addr') === '1');
    await page.click('#su_dmx_proto [data-v="sacn"]');
    check('sACN starts at universe 1', await page.inputValue('#su_dmx_uni') === '1');
    await page.click('#su_dmx_proto [data-v="artnet"]');
    await page.fill('#su_dmx_uni', '0');
    await page.click('[data-pick="suDmxNet"]');
    await page.click('.pick-opt[data-v="127.0.0.1"]');
    await page.click('#su_dmx_apply');
    await until('Apply saves the network', async () => (await api('/api/inputs')).settings.dmx.network === '127.0.0.1');
    await page.click('#suFold');
    check('channels 5 to 16 open and say what they do', await page.locator('.strip.idle:visible').count() === 12 && /not applied yet/.test(await page.getAttribute('.strip.idle', 'title')) && /GO/.test(await page.getAttribute('.strip[data-ch="15"]', 'title')));
    await page.click('#suFold');

    // ---- DMX with the laser on.
    await live();
    await page.click('#su_dmx_on');
    await asks('turning DMX on while lit asks', /goes dark until the desk sends/);
    await page.click('#askBtns [data-v="no"]');
    check('Cancel leaves DMX off', !(await state()).inputs.dmx.enabled);
    await page.click('#su_dmx_on');
    await page.click('#askBtns [data-v="go"]');
    await until('DMX is on and dark', async () => { const v = await state(); return v.inputs.dmx.status === 'waiting' && v.inputs.dmx.gain === 0; });
    await page.waitForFunction(() => /dark until the desk/.test(document.getElementById('su_dmx_note').textContent), null, { timeout: 3000 }).then(() => check('the page says it waits', true), async () => check('the page says it waits', false, await txt('#su_dmx_note')));
    await page.click('[data-for="dmx"] .su-close');
    await page.waitForSelector('#darkWhy:visible');
    check('the preview says why it is dark', /Waiting for DMX/.test(await txt('#darkWhy')));
    await page.click('[data-input-lamp="dmx"]');
    startDesk({ 1: 128, 2: 128, 3: 32, 4: 130 });
    await until('the desk is received', async () => (await state()).inputs.dmx.status === 'receiving');
    await page.waitForFunction(() => document.querySelector('[data-ch="1"] .val').textContent === '128');
    check('strips say what values mean', await page.evaluate(() => [0, 1, 2, 3].map(i => document.querySelector(`[data-ch="${i}"] .rd small`).textContent).join('|')) === 'Allowed|50%|Horizon Fan|13.1 Hz', await page.evaluate(() => [0, 1, 2, 3].map(i => document.querySelector(`[data-ch="${i}"] .rd small`).textContent).join('|')));
    await sleep(200);
    const seen = new Set();
    for (let i = 0; i < 12; i++) { seen.add(await txt('#levelChain .lim')); await sleep(35); }
    check('a strobe does not make the level chain flicker', seen.size === 1 && /50%/.test([...seen][0]), [...seen]);
    startDesk({ 1: 128, 2: 128, 3: 32 });
    await page.waitForFunction(() => /DMX\s*50%/.test(document.getElementById('levelChain').innerText));
    check('the level chain names the limit', /DMX/.test(await txt('#levelChain .lim')) && /5%/.test(await txt('#levelChain .sum')));
    check('live output shows inside Setup', await page.isVisible('#suLive'));
    await page.click('#su_dmx_on');
    await asks('turning DMX off while it holds the level asks', /holds output at 5%.*raises it to 10%/s);
    await page.click('#askBtns [data-v="no"]');
    await page.click('#su_dmx_on');
    await page.click('#askBtns [data-v="dark"]');
    await until('Blackout first: dark, armed, DMX off', async () => { const v = await state(); return v.output_state === 'armed' && !v.inputs.dmx.enabled && v.inputs.dmx.gain === 1; });
    await page.click('#su_dmx_on');
    await until('armed only: DMX goes on without a question', async () => (await state()).inputs.dmx.status === 'receiving');
    stopDesk();
    await page.waitForFunction(() => /Signal lost/.test(document.getElementById('su_dmx_note').textContent), null, { timeout: 5000 });
    check('signal loss is dark', (await state()).inputs.dmx.gain === 0);
    await page.click('#su_dmx_on');
    await until('DMX off gives the level back', async () => (await state()).inputs.dmx.gain === 1);

    // ---- Blackout with Setup open.
    for (const key of ['Space', 'Escape']) {
      if ((await state()).output_state !== 'armed') await page.click('#btnArm');
      await until(`${key}: armed`, async () => (await state()).output_state === 'armed');
      await settled();
      await page.click('#btnLaserOn');
      await until(`${key}: lit`, async () => (await state()).output_state === 'laser_on');
      await page.focus(key === 'Space' ? '#su_dmx_on' : '#su_dmx_uni');
      await page.keyboard.press(key);
      await until(`${key} blacks out in Setup`, async () => (await state()).output_state === 'armed');
      check(`${key} keeps Setup open and DMX off`, await page.isVisible('[data-for="dmx"]') && !(await state()).inputs.dmx.enabled);
    }
    await page.click('#btnDisarm');

    // ---- OSC: messages, a refused port, status targets.
    await page.click('.setup nav [data-page="osc"]');
    for (const a of ['/lasercube/cue/3', '/lasercube/cue/99']) udp.send(osc(a), OSC_PORT, '127.0.0.1');
    await page.waitForFunction(() => document.querySelectorAll('#suMon tr').length === 2);
    check('messages show the result', /Cue 3: Horizon Fan/.test(await txt('#suMon')) && /Ignored: there is no cue 99/.test(await txt('#suMon')));
    const taken = dgram.createSocket('udp4');
    await new Promise(r => taken.bind(0, '127.0.0.1', r));
    await page.fill('#su_osc_port', '80');
    check('a low port is refused before Apply', await page.isDisabled('#su_osc_apply'));
    await page.fill('#su_osc_port', String(taken.address().port));
    await page.click('#su_osc_apply');
    await page.waitForFunction(() => /in use/.test(document.getElementById('su_osc_note').textContent));
    s = await state();
    check('a taken port changes nothing', s.osc_port === OSC_PORT && s.inputs.osc.enabled && await page.inputValue('#su_osc_port') === String(taken.address().port), s.osc_port);
    await page.click('#su_osc_revert');
    taken.close();
    check('keys are unlit with no status target', await page.locator('.sd .on').count() === 0);
    const deck = dgram.createSocket('udp4');
    await new Promise(r => deck.bind(0, '127.0.0.1', r));
    const heard = new Promise(r => deck.once('message', m => r(m.toString('latin1'))));
    await page.click('#su_osc_tab [data-v="fb"]');
    await page.fill('#suFbPort', String(OSC_PORT));
    await page.click('#suFbAdd');
    await page.waitForFunction(() => /own OSC port/.test(document.getElementById('suFbErr').textContent));
    await page.fill('#suFbPort', String(deck.address().port));
    await page.click('#suFbAdd');
    check('status reaches the target', /^\/lasercube\/status\//.test(await Promise.race([heard, sleep(3000).then(() => '')])));
    await page.waitForFunction(() => document.querySelectorAll('.sd .on').length === 2);
    check('the state is Sending, never Connected', /Sending/.test(await txt('#suFb')) && !/Connected/.test(await txt('[data-for="osc"]')));
    await page.click('#suFb [data-del]');
    await until('Remove stops the status', async () => (await state()).inputs.osc.sending_to.length === 0);
    deck.close();
    await page.click('#su_osc_tab [data-v="adr"]');
    await page.waitForFunction(() => document.querySelectorAll('#suAdr tr').length > 15);
    check('addresses come from the engine list', /\/lasercube\/blackout/.test(await txt('#suAdr')));
    await page.click('#su_osc_tab [data-v="mon"]');

    // ---- MIDI: learn, a control used twice, timeout, remove, pickup.
    const map = (target, kind, number) => ({ port_name: 'Pad', channel: 0, kind, number, target, mode: 'momentary' });
    const idle = { state: 'idle', target: null, remaining_ms: null, captured: null, also_used_by: [] };
    const real = await api('/api/inputs');
    await page.route('**/api/inputs', async route => {
      if (route.request().method() === 'POST') midiCalls.push(route.request().postDataJSON());
      await route.fulfill({ json: { ...real, midi_devices: ['Pad', 'Other pad'], midi_devices_error: null, from_flags: [], settings: { ...real.settings, midi: { enabled: true, device: 'Pad' } } } });
    });
    await page.route('**/api/midi/*', async route => { midiCalls.push(route.request().postDataJSON()); await route.fulfill({ json: {} }); });
    midi = { enabled: true, connected: true, status: 'idle', source: 'Pad', gain: 1, mappings: [map({ kind: 'cue', id: 2 }, 'note', 36)], learn: idle, pickup_at: null, last_message: { kind: 'note_on', channel: 1, number: 36, value: 112 }, last_message_age_ms: 10 };
    await page.click('.setup nav [data-page="midi"]');
    await page.waitForFunction(() => /Note 36, ch 1$/.test(document.querySelector('[data-tile="cue2"] .b').textContent));
    check('the last message shows', await txt('#suMidiLast') === 'Note 36, ch 1, 112', await txt('#suMidiLast'));
    await page.click('[data-tile="blackout"] [data-act="learn"]');
    midi = { ...midi, learn: { ...idle, state: 'listening', target: { kind: 'blackout' }, remaining_ms: 9200 } };
    await page.waitForFunction(() => /MIDI is paused/.test(document.querySelector('[data-tile="blackout"]').textContent));
    check('learn counts down', /10 s left/.test(await txt('[data-tile="blackout"]')));
    check('other Learn buttons wait', await page.isDisabled('[data-tile="cue1"] [data-act="learn"]'));
    midi = { ...midi, learn: { ...idle, state: 'captured', target: { kind: 'blackout' }, captured: map({ kind: 'blackout' }, 'note', 36), also_used_by: [{ kind: 'cue', id: 2 }] } };
    await page.waitForFunction(() => /Also used by Cue 2 RGB Circle/.test(document.querySelector('[data-tile="blackout"]').textContent));
    await page.click('[data-tile="blackout"] [data-act="save"]');
    midi = { ...midi, learn: idle, mappings: [...midi.mappings, map({ kind: 'blackout' }, 'note', 36)] };
    await page.waitForFunction(() => /Note 36/.test(document.querySelector('[data-tile="blackout"] .b').textContent));
    await page.click('[data-tile="cue1"] [data-act="learn"]');
    midi = { ...midi, learn: { ...idle, state: 'listening', target: { kind: 'cue', id: 1 }, remaining_ms: 100 } };
    await page.waitForSelector('[data-tile="cue1"].learn');
    midi = { ...midi, learn: idle };
    await page.waitForFunction(() => document.getElementById('suToast').textContent === 'No control pressed. Nothing changed.');
    await page.click('[data-tile="cue2"] [data-act="unmap"]');
    check('MIDI steps reach the engine in order', JSON.stringify(midiCalls.filter(c => c.action || c.target)) === JSON.stringify([
      { action: 'start', target: { kind: 'blackout' } }, { action: 'confirm' }, { action: 'start', target: { kind: 'cue', id: 1 } }, { target: { kind: 'cue', id: 2 } }]), midiCalls);
    midi = { ...midi, gain: 0.4, pickup_at: 0.4, mappings: [map({ kind: 'gain' }, 'cc', 7)] };
    await page.waitForFunction(() => /Move to 40% to pick up/.test(document.querySelector('[data-tile="gain"]').textContent));
    check('a fader below the level is named', true);
    midi = { ...midi, status: 'unplugged', connected: false };
    await page.waitForFunction(() => /is unplugged/.test(document.getElementById('su_midi_note').textContent));
    check('Learn needs a device', await page.isDisabled('[data-tile="cue1"] [data-act="learn"]'));

    // ---- Fit: no window scroll, nothing cut off, both themes.
    for (const [w, h] of [[1440, 900], [1920, 1080], [1280, 720], [390, 844]]) for (const theme of ['dark', 'light']) {
      await page.setViewportSize({ width: w, height: h });
      await page.evaluate(t => { document.documentElement.dataset.avTheme = t; }, theme);
      for (const n of ['osc', 'dmx', 'midi']) {
        await page.evaluate(n => window.LCSetup.open(n), n);
        await sleep(130);
        const faults = () => page.evaluate(n => {
          const out = [], d = document.scrollingElement, p = document.querySelector(`[data-for="${n}"]`), b = p.querySelector('.su-body');
          if (d.scrollHeight > innerHeight || d.scrollWidth > innerWidth) out.push('window scrolls');
          if (b.scrollWidth > b.clientWidth + 1) out.push(`page body scrolls sideways ${b.scrollWidth}>${b.clientWidth}`);
          if (p.getBoundingClientRect().right > innerWidth + 1) out.push('page is cut off');
          for (const e of p.querySelectorAll('*')) if (e.childNodes.length && [...e.childNodes].some(c => c.nodeType === 3 && c.data.trim()) && e.offsetParent && parseFloat(getComputedStyle(e).fontSize) < 11) out.push(`small text: ${e.textContent.slice(0, 20)}`);
          if (innerWidth > 1300 && innerHeight >= 900 && b.scrollHeight > b.clientHeight + 1) out.push(`page body scrolls ${b.scrollHeight}>${b.clientHeight}`);
          return out;
        }, n);
        // The panels move after a resize, slowly on a busy CI machine. A page that
        // does not fit once they have settled still fails.
        let bad = await faults();
        for (let i = 0; i < 20 && bad.length; i++) { await sleep(100); bad = await faults(); }
        check(`${n} fits ${w}x${h} ${theme}`, bad.length === 0, bad);
        if (process.env.LC_SHOTS) await page.screenshot({ path: path.join(process.env.LC_SHOTS, `setup-${n}-${w}-${theme}.png`) });
      }
      check(`output bar is clear at ${w}x${h} ${theme}`, (await clear()).length === 0, await clear());
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    midi = null;

    // ---- A phone gets into Setup from the lamps too.
    await page.setViewportSize({ width: 390, height: 844 });
    await page.click('[data-for="midi"] .su-close');
    await page.click('[data-input-lamp="osc"]');
    check('a phone opens Setup from a lamp', await page.isVisible('[data-for="osc"]'));
    await page.setViewportSize({ width: 1440, height: 900 });

    // ---- The engine stops answering: no old value is shown as live.
    await page.click('.setup nav [data-page="dmx"]');
    server.kill('SIGSTOP');
    await page.waitForFunction(() => LCLink.lost(), null, { timeout: 15000 });
    await sleep(250);
    check('lamps, level and page say unknown', await txt('#su_dmx_lamp') === 'Unknown' && await txt('#outRing b') === '--' && !/\d/.test(await txt('#levelChain')) && await page.locator('.setup.lost').count() === 1,
      [await txt('#su_dmx_lamp'), await txt('#outRing b'), await txt('#levelChain')]);
    await page.focus('#su_dmx_on'); // the engine warning may lie over the switch
    await page.keyboard.press('Enter');
    check('nothing is sent meanwhile', /Nothing was sent/.test(await txt('#suToast')));
    server.kill('SIGCONT');
    await page.waitForFunction(() => !LCLink.lost() && document.getElementById('su_dmx_lamp').textContent === 'Off', null, { timeout: 8000 });
    check('readouts come back with the engine', await txt('#outRing b') !== '--');

    // ---- Browse takes the space over; Setup never sent an arm or Laser on.
    await page.evaluate(() => window.LCSetup.open('osc'));
    await page.evaluate(() => { document.getElementById('mediaBrowser').hidden = false; });
    await page.waitForFunction(() => document.getElementById('setup').hidden);
    check('opening the media browser closes Setup', true);
    check('no page errors', errors.length === 0, errors);
    check('only the output bar armed or lit', await page.evaluate(() => window.__outputClicks) === posts.filter(p => /arm_step|laser_on/.test(p)).length, [await page.evaluate(() => window.__outputClicks), posts.filter(p => /arm_step|laser_on/.test(p)).length]);
  } catch (e) {
    failed++;
    console.log(`FAIL stopped: ${e.message.split('\n')[0]} ${(e.stack.match(/setup_acceptance\.js:\d+/) || [''])[0]}`);
  } finally {
    stopDesk();
    udp.close();
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

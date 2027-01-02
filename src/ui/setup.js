// Setup: the Inputs pages OSC, DMX, MIDI and Watch, and the shell around the Output and
// System pages, whose markup is in index.html (menu system spec, sections 4, 6
// and 7). Also the input lamps in the status bar and the Level chain.
//
// - Setup covers the preview and timeline. The output bar stays live beside it.
// - Nothing here arms or turns the laser on.
// - A click that would raise the light, or cut it off at the desk, asks first.
// - The pages are built once and then patched, so typing and focus survive.
(function () {
  'use strict';
  const POP = document.documentElement.dataset.pop;
  const A = window.LCArt;
  const $ = id => document.getElementById(id);
  const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const S = () => (typeof state === 'undefined' ? null : state);
  const text = (el, v) => { if (el.textContent !== v) el.textContent = v; };
  const show = (el, on) => { if (el.hidden === !!on) el.hidden = !on; };
  const still = matchMedia('(prefers-reduced-motion: reduce)');
  const COLOR = { osc: '#35d3ea', dmx: '#c3e84e', midi: '#a77bff', watch: '#ff8f5a' };
  const NAME = { osc: 'OSC', dmx: 'DMX', midi: 'MIDI', watch: 'Watch' };
  const TRACED = ['osc', 'dmx', 'midi']; // the Inputs panel and the status bar

  let page = null;      // open page, or null
  let info = null;      // GET /api/inputs
  let addresses = null; // GET /api/osc/addresses
  const draft = { osc: null, dmx: null, watch: null };
  const failed = { osc: '', dmx: '', midi: '', watch: '' };
  const busy = { osc: false, dmx: false, midi: false, watch: false };

  // ---------- Lamps (C1, C2) ----------
  function lamp(n) {
    if (LCLink.lost()) return ['off', 'Unknown'];
    const i = S() && S().inputs && S().inputs[n];
    if (!i) return ['off', '--'];
    const inUse = /in use/.test(i.error || '');
    return ({
      osc: { off: ['off', 'Off'], listening: ['wait', 'Listening'], receiving: ['ok', 'Receiving'], error: ['err', inUse ? 'Port in use' : 'Cannot start'] },
      dmx: { off: ['off', 'Off'], waiting: ['wait', 'Waiting for signal'], receiving: ['ok', 'Receiving'], two_senders: ['warn', 'Two senders'], lost: ['warn', 'Signal lost'], error: ['err', inUse ? 'Port in use' : 'Cannot start'] },
      midi: { off: ['off', 'Off'], waiting: ['wait', 'Waiting for device'], idle: ['wait', 'Connected, idle'], receiving: ['ok', 'Receiving'], unplugged: ['warn', 'Device unplugged'], error: ['err', 'Cannot open device'] },
      watch: { off: ['off', 'Off'], listening: ['wait', i.phones && i.phones.length ? 'Ready' : 'No watch added'], receiving: ['ok', 'Connected'], error: ['err', inUse ? 'Port in use' : 'Cannot start'] },
    })[n][i.status] || ['off', '--'];
  }
  function paintLamp(el, n, words) {
    const [l, t] = lamp(n);
    if (el.dataset.l !== l) el.dataset.l = l;
    text(el, words ? t : NAME[n]);
    const full = `${NAME[n]}: ${t}`;
    const b = el.closest('button');
    if (b && b.title !== full) { b.title = full; b.setAttribute('aria-label', words === undefined ? `${full}. Open setup` : full); }
  }

  // ---------- Level chain (C14) ----------
  const pct = v => `${Math.round(v * 100)}%`;
  // A strobe drops the DMX gain to 0 several times a second. The chain and the
  // questions use the level between flashes, or they would read a random phase.
  const dmxGain = d => (d.strobe_hz && d.channels && !d.lost && d.channels[0] >= 32 && d.channels[0] <= 223 ? d.channels[1] / 255 : d.gain);
  const gains = (s = S()) => {
    const i = s && s.inputs;
    if (!i) return null;
    return { dim: s.safety.brightness_cap, dmx: i.dmx.enabled ? dmxGain(i.dmx) : 1, midi: i.midi.gain, audio: i.audio.enabled ? i.audio.gain : 1 };
  };
  const level = (g, without) => ['dim', 'dmx', 'midi', 'audio'].reduce((a, k) => (k === without ? a : a * g[k]), 1);
  const lit = () => !!S() && S().output_state === 'laser_on';

  function whyDark() {
    const g = gains();
    if (!g || !lit() || level(g) > 0.0005) return '';
    const d = S().inputs.dmx;
    if (d.enabled && g.dmx <= 0) {
      if (d.status === 'waiting') return 'Waiting for DMX';
      if (d.status === 'lost') return 'DMX signal lost';
      if (d.channels && (d.channels[0] < 32 || d.channels[0] > 223)) return 'DMX channel 1 holds the output dark';
      return 'DMX level is 0%';
    }
    if (g.midi <= 0) return 'MIDI level is 0%';
    if (g.dim <= 0) return 'Dimmer is 0%';
    return g.audio <= 0 ? 'Audio level is 0%' : '';
  }

  function paintChain() {
    const g = gains(), box = $('levelChain');
    if (!g) return;
    const i = S().inputs;
    const parts = [['Dim', g.dim, true, 'dim'], ['DMX', g.dmx, i.dmx.enabled, 'dmx'], ['MIDI', g.midi, i.midi.enabled || g.midi < 1, 'midi'], ['Audio', g.audio, i.audio.enabled, 'audio']].filter(p => p[2]);
    show(box, parts.length > 1);
    if (parts.length > 1) {
      const low = Math.min(...parts.slice(1).map(p => p[1]));
      const html = parts.map(([n, v, , k]) => `<div class="${k !== 'dim' && v === low && v < 0.995 ? 'lim' : ''}"><span>${n}</span><b>${pct(v)}</b></div>`).join('') + `<div class="sum"><span>Out</span><b>${pct(level(g))}</b></div>`;
      if (box.dataset.h !== html) { box.dataset.h = html; box.innerHTML = html; }
    }
    if (outRing) outRing(level(g) * 100);
    const w = whyDark(), el = $('darkWhy');
    show(el, !!w);
    if (w) text(el.lastElementChild, w);
  }
  // The engine stopped answering: the last values are history, so none is shown.
  function paintLost() {
    for (const b of $('levelChain').querySelectorAll('b')) text(b, '--');
    for (const d of $('levelChain').children) d.classList.remove('lim');
    delete $('levelChain').dataset.h;
    if (outRing) outRing(null);
    show($('darkWhy'), false);
  }
  const outRing = $('outRing') ? A.ring($('outRing'), '% OUT') : null;

  // ---------- Page markup ----------
  const head = (n, sub) => `<div class="su-head" style="--c:${COLOR[n]}"><span class="badge">${A.icon(n, COLOR[n])}</span><div><h2 tabindex="-1">${NAME[n]}</h2><small>${sub}</small></div>
    <button type="button" class="su-sw" role="switch" aria-checked="false" id="su_${n}_on" aria-label="${NAME[n]}">Off</button><span class="hw-lamp" id="su_${n}_lamp" role="status"></span><span class="sp"></span><button type="button" class="su-close">Close setup</button></div>
    <div class="su-note" id="su_${n}_note" role="alert" hidden><span></span><button type="button" hidden>Try again</button></div>`;
  const apply = n => `<div class="su-row"><button type="button" class="su-go" id="su_${n}_apply" disabled>Apply</button><button type="button" id="su_${n}_revert" disabled>Revert</button></div>`;
  const seg = (id, label, items) => `<div class="su-seg" role="radiogroup" aria-label="${label}" id="${id}">${items.map(([v, t]) => `<button type="button" role="radio" aria-checked="false" data-v="${v}">${t}</button>`).join('')}</div>`;

  const CH = [
    ['Enable', 'power', '#2fe08c'], ['Intensity', 'level', '#c3e84e'], ['Cue', 'pads', '#35d3ea'], ['Shutter', 'shut', '#a77bff'],
    ['Color mode', 'color'], ['Red', 'drop'], ['Green', 'drop'], ['Blue', 'drop'], ['Size', 'size'], ['Position X', 'px'], ['Position Y', 'py'],
    ['Rotation', 'rot'], ['Speed', 'speed'], ['Audio', 'audio'], ['Not used', 'none'], ['Timeline', 'go'],
  ];
  const strips = CH.map(([name, ic, c], i) => i < 4
    ? `<div class="strip" style="--c:${c}" data-ch="${i}"><div class="cap">${A.icon(ic, c)}<b>${name}</b><small>Ch ${i + 1} · <span class="ad"></span></small></div><div class="mid"><div class="scale" aria-hidden="true"><span>255</span><span>192</span><span>128</span><span>64</span><span>0</span></div>${A.ladder()}</div><div class="rd"><span class="val">--</span><small></small></div></div>`
    : `<div class="strip idle" data-ch="${i}" title="Channel ${i + 1}, ${name}${i < 14 ? ': read, but not applied yet' : i === 15 ? ': 10 to 19 is GO, 20 to 29 is BACK' : ''}" hidden><div class="cap">${A.icon(ic)}<small>${i + 1}</small></div><div class="mid">${A.ladder()}</div><div class="rd"><span class="val">--</span></div></div>`).join('');

  // The suggested Stream Deck XL page, tools/osc-templates/README.md. [address, label, what it shows]
  const cueKey = n => ({ cue: n, a: `/lasercube/cue/${n}` });
  const dimKey = v => ({ dim: v, a: `/lasercube/dimmer ${(v / 100).toFixed(2)}`, label: 'Dim %' });
  const BO = { bo: true, a: '/lasercube/blackout', label: 'Blackout' };
  const DECK = [
    cueKey(1), cueKey(2), cueKey(3), cueKey(4), cueKey(5), dimKey(10), dimKey(25), BO,
    cueKey(6), cueKey(7), cueKey(8), cueKey(9), cueKey(10), dimKey(50), dimKey(100), BO,
    { mode: 'show', a: '/lasercube/mode show', label: 'Live', ic: 'pads', c: '#2fe08c' }, { mode: 'burn', a: '/lasercube/mode burn', label: 'Forge', ic: 'bolt', c: '#4c9dff' }, cueKey(11), null, null, dimKey(0), null, BO,
    { st: 'state', a: '/lasercube/status/state', label: 'State' }, { st: 'dimmer', a: '/lasercube/status/dimmer_pct', label: 'Dimmer' }, { st: 'usb', a: '/lasercube/status/usb', label: 'USB' }, { st: 'watchdog', a: '/lasercube/status/watchdog', label: 'Watchdog' }, { st: 'event', a: '/lasercube/status/event', label: 'Last event' }, null, null, BO,
  ];

  const root = $('setup');
  root.innerHTML = `
  <nav aria-label="Setup pages"><p>Inputs</p>${Object.keys(NAME).map(n => `<button type="button" data-page="${n}" style="--c:${COLOR[n]}">${A.icon(n)}<span>${NAME[n]}</span><span class="hw-lamp" data-lamp="${n}" aria-hidden="true"></span></button>`).join('')}
    ${[['Output', [['usb', 'cube', 'Cube and USB']]], ['System', [['diag', 'diag', 'Diagnostics'], ['log', 'log', 'Session log'], ['reports', 'report', 'Problem reports'], ['keys', 'keys', 'Keyboard'], ['about', 'about', 'About']]]].map(([g, l]) => `<p>${g}</p>${l.map(([n, i, t]) => `<button type="button" data-page="${n}">${A.icon(i)}<span>${t}</span></button>`).join('')}`).join('')}
    <canvas id="suLive" width="320" height="240" aria-label="Live output" hidden></canvas></nav>
  <div class="su-page" data-for="osc" hidden>${head('osc', 'Stream Deck, QLab, Millumin')}
    <div class="su-body osc">
      <div class="su-box"><div class="bb"><div class="su-f">
        <div style="width:110px"><label for="su_osc_port">Listen port</label><input id="su_osc_port" type="text" inputmode="numeric" autocomplete="off" aria-describedby="su_osc_hint"></div>
        <div id="oscCell"><span class="l">Listening on</span><b class="rd one" id="oscStat">--</b></div>
        <div><span class="l">Accept from</span><span class="rd one">This computer</span></div>
        <div class="grow"><span class="l">&nbsp;</span><span class="hint" id="su_osc_hint"></span></div>
        <div><span class="l">&nbsp;</span>${apply('osc')}</div></div></div></div>
      <div class="su-box"><div class="bh">${A.icon('deck', '#35d3ea')}<h3>Stream Deck XL</h3><span class="hint" id="suDeckHint"></span></div>
        <div class="sd" id="suDeck">${DECK.map((k, i) => (k ? `<button type="button" data-k="${i}" class="${k.bo ? 'bo' : ''}"></button>` : '<span class="spare" title="Spare key"></span>')).join('')}</div></div>
      <div class="su-box list"><div class="bh">${seg('su_osc_tab', 'OSC details', [['mon', 'Last messages'], ['fb', 'Send status to'], ['adr', 'Addresses']])}<span class="sp"></span><span class="hint" id="suTabHint"></span></div>
        <div class="scroll" data-tab="mon"><p class="empty" id="suMonEmpty">No messages yet. Press a button on your controller to test it.</p><table><tbody id="suMon"></tbody></table></div>
        <div class="scroll" data-tab="fb" hidden><table><tbody id="suFb"></tbody></table><div class="add"><div class="su-row"><input id="suFbHost" type="text" aria-label="Computer" value="127.0.0.1" autocomplete="off" spellcheck="false"><input id="suFbPort" type="text" inputmode="numeric" aria-label="Port" value="12321" autocomplete="off"><button type="button" id="suFbAdd">Add</button><span class="bad-t" id="suFbErr" role="alert"></span></div>
          <p class="hint">For Companion on this computer, use 127.0.0.1 and port 12321, then turn on Listen for feedback in its Generic OSC connection.</p></div></div>
        <div class="scroll" data-tab="adr" hidden><table><tbody id="suAdr"></tbody></table></div></div>
    </div></div>
  <div class="su-page" data-for="dmx" hidden>${head('dmx', 'Art-Net or sACN from a lighting desk')}
    <div class="su-body dmx">
      <div class="su-two"><div class="su-box"><div class="bh"><h3>Connection</h3><span class="sp"></span><span class="hint" id="su_dmx_hint"></span></div><div class="bb"><div class="su-f">
        <div><span class="l">Protocol</span>${seg('su_dmx_proto', 'Protocol', [['artnet', 'Art-Net'], ['sacn', 'sACN']])}</div>
        <div style="width:86px"><label for="su_dmx_uni">Universe</label><input id="su_dmx_uni" type="text" inputmode="numeric" autocomplete="off" aria-describedby="su_dmx_hint"></div>
        <div style="width:86px"><label for="su_dmx_addr">Address</label><input id="su_dmx_addr" type="text" inputmode="numeric" autocomplete="off" aria-describedby="su_dmx_hint"></div>
        <div class="grow net"><label for="suDmxNet">Network</label><select id="suDmxNet"></select></div></div>
        <div class="su-row wrap">${apply('dmx')}<span class="sp"></span><span class="hint">Desk fixture files</span><button type="button" data-fixture="gdtf">GDTF</button><button type="button" data-fixture="ma2">MA2</button></div></div></div>
      <div class="su-box sig"><div id="suDmxRing" style="--c:#c3e84e"></div><div><canvas class="trace" id="suDmxTrace" aria-hidden="true"></canvas><dl><dt>Desk</dt><dd id="suDmxDesk">--</dd><dt>Last packet</dt><dd id="suDmxAge">--</dd></dl><span class="hint">If it stops: dark after 2.5 s, disarm after 10 s</span></div></div></div>
      <div class="su-box"><div class="bank" id="suBank">${strips}<button type="button" class="fold" id="suFold" aria-expanded="false"><span>Show 5 to 16</span><small>5 to 14 not applied yet. 16 is timeline GO, BACK</small></button></div></div>
    </div></div>
  <div class="su-page" data-for="midi" hidden>${head('midi', 'Pads, keys and faders')}
    <div class="su-body midi">
      <div class="su-box"><div class="bb"><div class="su-f end">
        <div style="width:240px"><label for="suMidiDev">Device</label><select id="suMidiDev"></select></div>
        <div style="width:220px"><span class="l">Last message</span><span class="rd one" id="suMidiLast">--</span></div>
        <div class="grow"><span class="l">Activity</span><canvas class="trace boxed" id="suMidiTrace" aria-hidden="true"></canvas></div></div></div></div>
      <div class="su-box map"><div class="bh"><h3>Control map</h3><span class="hint">Saved in the show file. Opening a show replaces it.</span><span class="sp"></span><span class="hint">MIDI cannot arm or turn the laser on.</span></div>
        <div class="surf"><div class="tiles" id="suCues"></div><div class="side" id="suSide"></div></div></div>
    </div></div>
  <div class="su-page" data-for="watch" hidden>${head('watch', 'Apple Watch, through your iPhone')}
    <div class="su-body watch">
      <div class="su-box"><div class="bb"><div class="su-f">
        <div style="width:260px"><label for="suWatchNet">Network</label><select id="suWatchNet"></select></div>
        <div style="width:110px"><label for="su_watch_port">Port</label><input id="su_watch_port" type="text" inputmode="numeric" autocomplete="off" aria-describedby="su_watch_hint"></div>
        <div style="width:210px"><span class="l">Listening at</span><b class="rd one" id="suWatchAt">--</b></div>
        <div class="grow"><span class="l">&nbsp;</span><span class="hint" id="su_watch_hint"></span></div>
        <div><span class="l">&nbsp;</span>${apply('watch')}</div></div></div></div>
      <div class="su-box list"><div class="bh">${A.icon('watch', COLOR.watch)}<h3>Paired phones</h3><span class="hint">The watch can stop the laser and run the show. It cannot arm or turn the laser on.</span><span class="sp"></span><button type="button" class="su-go" id="suWatchAdd">Add a watch</button></div>
        <div class="pairing" id="suPair" hidden><div class="qr" id="suQr" role="img" aria-label="Pairing code"></div><div><h3>Scan this with the Laser Live app on your iPhone</h3>
          <p>1. Put the iPhone on the same network as this computer.</p><p>2. Open Laser Live on the iPhone and tap Pair.</p><p>3. Allow local network access when the iPhone asks.</p>
          <p class="hint">If nothing happens, allow Laser Live through the firewall on this computer.</p>
          <div class="su-row"><button type="button" id="suPairStop">Cancel</button><b class="m" id="suPairLeft"></b></div></div></div>
        <div class="scroll"><p class="empty" id="suPhonesEmpty">No phone is paired yet.</p><table><tbody id="suPhones"></tbody></table></div></div>
    </div></div>`;

  // The Output and System pages.
  root.append(...$('setupPages').children);
  $('setupPages').remove();
  const isInput = n => n in NAME;
  let about = null; // GET /api/flight, for the version
  $('suLogExport').onclick = () => $('btnLogExport').click();
  function paintSystem(s) {
    if (page === 'log' && $('suLog').innerHTML !== $('logList').innerHTML) {
      $('suLog').innerHTML = $('logList').innerHTML;
      for (const e of $('suLog').querySelectorAll('[id]')) e.removeAttribute('id');
    }
    if (page === 'usb') text($('usbSource'), s.allow_usb ? 'Source: the LaserCube on USB. Change it in the app menu, Source.' : 'Source: Simulator, so no cube is used. To drive the cube, choose Hardware USB in the app menu, Source.');
    if (page === 'about' && about) text($('aboutBuild'), `Version ${about.app_version} · build ${about.build_sha} · ${about.platform}`);
  }

  // ---------- Engine calls ----------
  async function call(url, body) {
    let r;
    try {
      r = await fetch(url, body === undefined ? {} : { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
    } catch (_) { throw new Error('The engine is not answering, so the change may not have been made.'); }
    const t = await r.text();
    let v = null;
    try { v = JSON.parse(t); } catch (_) { /* plain text error */ }
    if (!r.ok) throw Object.assign(new Error((v && v.error) || t || `Error ${r.status}`), { light: v && v.light });
    return v;
  }
  async function refresh() {
    try { info = await call('/api/inputs'); paint(); } catch (_) { /* the next tick asks again */ }
  }
  // One change at a time per input. On refusal the engine kept what it had.
  // Returns true, false, or the engine's numbers when the operator must be asked.
  async function save(n, change) {
    if (busy[n]) return false;
    busy[n] = true;
    failed[n] = '';
    paint();
    try {
      info = await call('/api/inputs', { input: n, ...change });
      if (info.save_error) say(info.save_error);
      return true;
    } catch (e) {
      if (e.light) return e.light;
      failed[n] = e.message;
      return false;
    } finally {
      busy[n] = false;
      paint();
    }
  }

  let sayTimer = 0;
  function say(t) {
    const el = $('suToast');
    el.textContent = t;
    el.hidden = false;
    clearTimeout(sayTimer);
    sayTimer = setTimeout(() => { el.hidden = true; }, 3500);
  }
  async function copy(t) {
    try { await navigator.clipboard.writeText(t); say(`Copied ${t}`); } catch (_) { say(t); }
  }

  // ---------- Questions while the laser is on ----------
  // They go by the engine's state at the click, not the page's last poll, which
  // can be from before the light went on. A Laser on with no answer yet counts
  // as lit. With no answer about the state, nothing is sent.
  // The light can still change before the change lands, so what was approved goes
  // with it: {} when nobody had to be asked. The engine compares that with its
  // own light and refuses with fresh numbers, and the question comes again. An
  // approval is used for one request only (T288).
  async function litNow() {
    const s = await freshState();
    if (!s) { say('The engine is not answering. Nothing was sent.'); return null; }
    return { s, lit: s.output_state === 'laser_on' || LCLink.lighting() };
  }
  // `without`: the input whose level goes away. Resolves to what was approved, or null.
  async function mayRaise(without, title, what) {
    const at = await litNow();
    if (!at) return null;
    const g = gains(at.s);
    if (!at.lit || !g) return {};
    // Without audio, which moves with every beat and scales both.
    const still = { ...g, audio: 1 };
    return (level(g, without) <= level(g) + 0.0005) ? {} : askRaise(title, what, { from: level(still), to: level(still, without), audio: g.audio });
  }
  async function askRaise(title, what, { from, to, audio }) {
    const now = from * audio, then = to * audio;
    const v = await ask(title, `The laser is on. ${what} holds output at ${pct(now)}. This raises it to ${pct(then)}.`, [
      { label: 'Blackout first', value: 'dark', cls: 'go', focus: true },
      { label: 'Keep light', value: 'go' },
      { label: 'Cancel', value: 'no' },
    ]);
    if (v === 'dark') {
      await blackout(); // says so on screen when the engine does not confirm it
      return !LCLink.lost() && !lit() ? {} : null;
    }
    return v === 'go' ? { raise: { from, to } } : null;
  }
  async function mayDarken(title) {
    const at = await litNow();
    if (!at) return null;
    return at.lit ? askDark(title) : {};
  }
  async function askDark(title) {
    return await ask(title, 'The laser is on. Output goes dark until the desk sends a signal.', [
      { label: title.replace('?', ''), value: 'go', cls: 'go', focus: true }, { label: 'Cancel', value: 'no' },
    ]) === 'go' ? { dark: true } : null;
  }
  // `send(approved)` resolves to the engine's numbers when it wants the question.
  async function withApproval(approved, title, what, send) {
    while (approved) {
      const r = await send(approved);
      if (!r || !r.change) return r;
      approved = await (r.change === 'dark' ? askDark(title) : askRaise(title, what, r));
    }
    return false;
  }

  async function turn(n, on) {
    if (LCLink.lost()) { say('The engine is not answering. Nothing was sent.'); return; }
    if (n === 'midi' && on && !info.settings.midi.device) { failed.midi = 'Choose a MIDI device first.'; paint(); return; }
    const more = n === 'watch' && on ? { network: watchNow().network || undefined, port: num(watchNow().port) || undefined } : {};
    const title = `Turn ${NAME[n]} ${on ? 'on' : 'off'}?`;
    const done = n === 'osc' || n === 'watch' ? await save(n, { enabled: on, ...more })
      : await withApproval(on ? (n === 'dmx' ? await mayDarken(title) : {}) : await mayRaise(n, title, NAME[n]), title, NAME[n], approved => save(n, { enabled: on, approved }));
    if (done) { if (n === 'watch') { draft.watch = null; paint(); } } else return;
    say(`${NAME[n]} ${on ? 'on' : 'off'}.`);
  }

  // ---------- OSC page ----------
  const num = v => (/^\d{1,6}$/.test(String(v).trim()) ? Number(v) : NaN);
  function paintForm(n, dirty, ok) {
    $(`su_${n}_apply`).disabled = !dirty || !ok || busy[n];
    $(`su_${n}_revert`).disabled = !dirty || busy[n];
  }
  function field(el, v) { if (document.activeElement !== el && el.value !== String(v)) el.value = v; }

  function oscForm() {
    const d = draft.osc, port = d ? d.port : info.settings.osc.port, n = num(port), ok = n >= 1024 && n <= 65535;
    field($('su_osc_port'), port);
    $('su_osc_port').classList.toggle('bad', !ok);
    $('su_osc_port').setAttribute('aria-invalid', String(!ok));
    text($('su_osc_hint'), ok ? 'Only programs on this computer can send commands.' : 'Use a port from 1024 to 65535.');
    $('su_osc_hint').classList.toggle('bad-t', !ok);
    paintForm('osc', !!d && String(d.port) !== String(info.settings.osc.port), ok);
  }
  $('su_osc_port').addEventListener('input', e => { draft.osc = { port: e.target.value }; oscForm(); });
  $('su_osc_apply').onclick = async () => { if (await save('osc', { port: num(draft.osc.port) })) { draft.osc = null; paint(); say(`OSC listens on port ${info.settings.osc.port}.`); } };
  $('su_osc_revert').onclick = () => { draft.osc = null; failed.osc = ''; $('su_osc_port').value = info.settings.osc.port; paint(); };

  let oscTab = 'mon', monTop = -1;
  function setTab(v) {
    oscTab = v;
    for (const el of root.querySelectorAll('[data-tab]')) show(el, el.dataset.tab === v);
    if (v === 'adr' && !addresses) call('/api/osc/addresses').then(a => {
      addresses = a;
      $('suAdr').innerHTML = a.commands.map(c => `<tr><td class="m">${esc(c.address)}</td><td class="m">${esc(c.args)}</td><td>${esc(c.effect)}</td></tr>`).join('');
    }).catch(e => say(e.message));
    paint();
  }
  const clockOf = ms => { const d = new Date(ms), p = (v, n = 2) => String(v).padStart(n, '0'); return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`; };

  function deckKey(k, s, sending) {
    let top = '', label = k.label, c = k.c || '', on = false;
    if (k.cue) {
      const cue = s.cues.find(x => x.id === k.cue);
      const pat = cue ? cue.pattern : 'blank';
      top = A.glyph(pat); label = cue ? cue.label : 'Empty'; c = A.color(pat);
      on = sending && s.active_cue === k.cue;
    } else if (k.dim !== undefined) {
      top = `<b class="v">${k.dim}</b>`; c = '#ff4fd8';
    } else if (k.mode) {
      top = A.icon(k.ic, k.c); on = sending && s.op_mode === k.mode;
    } else if (k.st) {
      const v = {
        state: [{ disarmed: 'SAFE', armed: 'ARMED', laser_on: 'ON' }[s.output_state] || '--', '#a3abba'],
        dimmer: [pct(s.safety.brightness_cap), '#ff4fd8'],
        usb: [!s.usb.allowed ? 'SIM' : s.usb.connected ? 'USB' : 'NONE', '#4c9dff'],
        watchdog: [s.watchdog_ok ? 'OK' : 'LATE', s.watchdog_ok ? '#2fe08c' : '#ffb937'],
        event: ['LOG', '#35d3ea'],
      }[k.st];
      // Without a status target the real key would be blank too.
      top = `<b class="v s">${sending ? v[0] : '--'}</b>`; c = sending ? v[1] : '#5d6672';
    }
    return { html: `${k.bo ? '' : top}<span>${esc(label)}</span>`, c, on };
  }
  function paintDeck(s, i) {
    const sending = i.enabled && i.sending_to.length > 0;
    text($('suDeckHint'), sending ? 'Status is being sent, so keys light. Click a key to copy its OSC address.' : 'The suggested layout. Click a key to copy its OSC address. Keys light once you add a place to send status to.');
    for (const b of $('suDeck').querySelectorAll('button')) {
      const k = DECK[b.dataset.k], v = deckKey(k, s, sending), key = `${v.html}|${v.c}|${v.on}`;
      if (b.dataset.key === key) continue;
      b.dataset.key = key;
      b.innerHTML = v.html;
      b.style.setProperty('--c', v.c || '#000');
      b.classList.toggle('on', v.on);
      b.title = k.a;
      b.setAttribute('aria-label', `${b.textContent.trim()}. Copy ${k.a}`);
    }
  }
  $('suDeck').addEventListener('click', e => { const b = e.target.closest('button'); if (b) copy(DECK[b.dataset.k].a); });

  function paintOsc(s) {
    const i = s.inputs.osc;
    oscForm();
    paintDeck(s, i);
    for (const b of $('su_osc_tab').children) {
      const on = b.dataset.v === oscTab;
      b.setAttribute('aria-checked', String(on)); b.tabIndex = on ? 0 : -1;
    }
    text($('suTabHint'), oscTab === 'mon' ? `${i.dropped} dropped` : oscTab === 'fb' ? 'OSC cannot confirm that a message arrived.' : 'Commands Laser Live accepts');
    const top = i.messages.length ? i.messages[0].id : 0;
    if (top !== monTop) {
      monTop = top;
      show($('suMonEmpty'), !top);
      $('suMon').innerHTML = i.messages.map(m => `<tr class="${m.ok ? '' : 'no'}"><td class="m">${clockOf(m.at_ms)}</td><td class="m">${esc(m.sender)}</td><td class="m">${esc(m.address)}</td><td class="m">${esc(m.value)}</td><td>${esc(m.result)}</td></tr>`).join('');
    }
    const fb = info.settings.osc.feedback, key = JSON.stringify([fb, i.enabled, i.sending_to.length]);
    if ($('suFb').dataset.key !== key) {
      $('suFb').dataset.key = key;
      $('suFb').innerHTML = fb.map((t, n) => { const at = t.lastIndexOf(':'); return `<tr><td class="m">${esc(t.slice(0, at))}</td><td class="m">${esc(t.slice(at + 1))}</td><td><span class="hw-lamp" data-l="${i.enabled ? 'ok' : 'off'}">${i.enabled ? 'Sending' : 'Off'}</span></td><td class="r"><button type="button" data-del="${n}" aria-label="Stop sending status to ${esc(t)}">Remove</button></td></tr>`; }).join('')
        || '<tr><td class="hint">Nothing receives status yet. Add Companion to light Stream Deck buttons.</td></tr>';
    }
  }
  $('suFb').addEventListener('click', async e => {
    const b = e.target.closest('[data-del]');
    if (!b) return;
    const list = info.settings.osc.feedback.filter((_, i) => i !== Number(b.dataset.del));
    if (await save('osc', { feedback: list })) { say('Status target removed.'); $('suFbHost').focus(); }
  });
  async function addTarget() {
    const host = $('suFbHost').value.trim(), port = num($('suFbPort').value), err = $('suFbErr');
    err.textContent = '';
    if (!host || /[\s/:]/.test(host)) { err.textContent = 'Type a computer name or address.'; return; }
    if (!(port >= 1 && port <= 65535)) { err.textContent = 'Use a port from 1 to 65535.'; return; }
    const t = `${host}:${port}`;
    if (info.settings.osc.feedback.includes(t)) { err.textContent = 'Already in the list.'; return; }
    if (await save('osc', { feedback: [...info.settings.osc.feedback, t] })) say(`Sending status to ${t}.`);
    else { err.textContent = failed.osc; failed.osc = ''; paint(); }
  }
  $('suFbAdd').onclick = addTarget;
  for (const id of ['suFbHost', 'suFbPort']) $(id).addEventListener('keydown', e => { if (e.key === 'Enter') addTarget(); });

  // ---------- DMX page ----------
  const DMX = ['protocol', 'universe', 'start_address', 'network'];
  const dmxNow = () => draft.dmx || Object.fromEntries(DMX.map(k => [k, info.settings.dmx[k]]));
  function editDmx(k, v) {
    draft.dmx = { ...dmxNow(), [k]: v };
    // sACN has no universe 0.
    if (k === 'protocol' && v === 'sacn' && num(draft.dmx.universe) === 0) { draft.dmx.universe = 1; $('su_dmx_uni').value = 1; }
    dmxForm();
  }
  function dmxForm() {
    const d = dmxNow(), art = d.protocol === 'artnet', u = num(d.universe), a = num(d.start_address);
    const uok = art ? u >= 0 && u <= 32767 : u >= 1 && u <= 63999, aok = a >= 1 && a <= 497;
    field($('su_dmx_uni'), d.universe);
    field($('su_dmx_addr'), d.start_address);
    for (const [id, ok] of [['su_dmx_uni', uok], ['su_dmx_addr', aok]]) { $(id).classList.toggle('bad', !ok); $(id).setAttribute('aria-invalid', String(!ok)); }
    text($('su_dmx_hint'), !aok ? 'Start address must be 1 to 497.' : !uok ? (art ? 'Art-Net universe must be 0 to 32767.' : 'sACN universe must be 1 to 63999.') : `Uses addresses ${a} to ${a + 15}.`);
    $('su_dmx_hint').classList.toggle('bad-t', !aok || !uok);
    for (const b of $('su_dmx_proto').children) { const on = b.dataset.v === d.protocol; b.setAttribute('aria-checked', String(on)); b.tabIndex = on ? 0 : -1; }
    const sel = $('suDmxNet');
    const nets = [['0.0.0.0', 'All networks'], ...info.networks.map(n => [n.address, `${/^127\./.test(n.address) ? 'This computer' : n.name} ${n.address}`])];
    if (!nets.some(n => n[0] === d.network)) nets.push([d.network, `${d.network}, not connected`]);
    options(sel, nets, d.network);
    paintForm('dmx', !!draft.dmx && DMX.some(k => String(d[k]) !== String(info.settings.dmx[k])), uok && aok);
  }
  function options(sel, items, v) {
    // A list that is still empty fills even with the operator on it.
    if (sel.options.length && window.pickBusy && window.pickBusy(sel)) return;
    const key = JSON.stringify(items);
    if (sel.dataset.key !== key) { sel.dataset.key = key; sel.replaceChildren(...items.map(([k, t]) => new Option(t, k))); sel.value = v; } else if (sel.value !== v) sel.value = v;
  }
  $('su_dmx_uni').addEventListener('input', e => editDmx('universe', e.target.value));
  $('su_dmx_addr').addEventListener('input', e => editDmx('start_address', e.target.value));
  $('suDmxNet').addEventListener('change', e => editDmx('network', e.target.value));
  $('su_dmx_revert').onclick = () => { draft.dmx = null; failed.dmx = ''; $('su_dmx_uni').value = info.settings.dmx.universe; $('su_dmx_addr').value = info.settings.dmx.start_address; paint(); };
  $('su_dmx_apply').onclick = async () => {
    const title = 'Apply DMX settings?', first = info.settings.dmx.enabled ? await mayDarken(title) : {};
    const d = dmxNow();
    if (await withApproval(first, title, 'DMX', approved => save('dmx', { protocol: d.protocol, universe: num(d.universe), start_address: num(d.start_address), network: d.network, approved }))) { draft.dmx = null; paint(); say('DMX settings applied.'); }
  };
  root.addEventListener('click', async e => {
    const b = e.target.closest('[data-fixture]');
    if (!b) return;
    const name = b.dataset.fixture === 'gdtf' ? 'LaserCube_Control_16ch.gdtf' : 'LaserCube_Control_16ch_MA2.xml';
    try {
      const r = await fetch(`/api/fixtures/${b.dataset.fixture}`);
      if (!r.ok) throw new Error(`Error ${r.status}`);
      const url = URL.createObjectURL(await r.blob()), a = document.createElement('a');
      a.href = url; a.download = name;
      document.body.append(a); a.click(); a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
      say(`Saved ${name}.`);
    } catch (_) { say('The fixture file did not save.'); }
  });

  let allCh = false;
  $('suFold').onclick = () => { allCh = !allCh; paint(); };
  const dmxRing = A.ring($('suDmxRing'), '% DMX');
  const age = ms => (ms == null ? '--' : ms < 1000 ? `${ms} ms ago` : ms < 60000 ? `${(ms / 1000).toFixed(1)} s ago` : 'over a minute ago');
  function meaning(ch, v, s) {
    if (ch === 0) return v < 32 ? 'Dark' : v < 224 ? 'Allowed' : 'Disarm';
    if (ch === 1) return pct(v / 255);
    if (ch === 2) { const n = v >= 10 && v < 120 ? Math.floor(v / 10) : 0, c = s.cues.find(x => x.id === n); return n ? (c ? c.label : `Cue ${n}, empty`) : 'No change'; }
    return v >= 10 && v < 250 ? `${(1 + ((v - 10) / 239) * 24).toFixed(1)} Hz` : 'Open';
  }
  function paintDmx(s) {
    const i = s.inputs.dmx, live = i.status === 'receiving' || i.status === 'two_senders';
    dmxForm();
    dmxRing(i.enabled && i.status !== 'error' ? dmxGain(i) * 100 : null);
    text($('suDmxDesk'), i.sender && i.status !== 'waiting' ? i.sender : '--');
    text($('suDmxAge'), age(i.signal_age_ms));
    $('suBank').classList.toggle('all', allCh);
    $('suFold').setAttribute('aria-expanded', String(allCh));
    text($('suFold').firstElementChild, allCh ? 'Hide 5 to 16' : 'Show 5 to 16');
    for (const el of $('suBank').querySelectorAll('.strip')) {
      const ch = Number(el.dataset.ch), v = live && i.channels ? i.channels[ch] : null;
      if (ch > 3) { show(el, allCh); if (!allCh) continue; }
      A.setLadder(el.querySelector('.hw-lad'), v == null ? 0 : v / 2.55);
      text(el.querySelector('.val'), v == null ? '--' : String(v));
      if (ch < 4) { text(el.querySelector('.ad'), String(info.settings.dmx.start_address + ch)); text(el.querySelector('.rd small'), v == null ? 'No signal' : meaning(ch, v, s)); }
    }
  }

  // ---------- MIDI page ----------
  const keyOf = t => t.kind + (t.id || '');
  const control = m => `${m.kind === 'note' ? 'Note' : 'CC'} ${m.number}, ch ${m.channel + 1}`;
  const nameOf = (t, s) => ({ blackout: 'Blackout', disarm: 'Disarm', gain: 'Level', tap_tempo: 'Tap tempo', timeline_go: 'Timeline GO', timeline_back: 'Timeline BACK' }[t.kind] || `Cue ${t.id}${(c => (c ? ` ${c.label}` : ''))(s.cues.find(x => x.id === t.id))}`);
  let tiles = '', learning = null, tilesOf = {};
  function tile(t, title, c, art, s) {
    const m = s.inputs.midi.mappings.find(x => keyOf(x.target) === keyOf(t)), L = s.inputs.midi.learn, k = keyOf(t);
    const mine = L.target && keyOf(L.target) === k && L.state !== 'idle', got = mine && L.captured;
    tilesOf[k] = t;
    const mid = !mine ? art : `<div class="msg">${got ? `<b>${esc(control(got))}</b>${L.also_used_by.length ? `<span class="warn">Also used by ${esc(L.also_used_by.map(x => nameOf(x, s)).join(', '))}. Both can be kept.</span>` : ''}` : 'Press or move a control. MIDI is paused.'}</div>`;
    const acts = mine ? `${got ? `<button type="button" class="su-go" data-act="save" data-t="${k}">Save</button>` : ''}<button type="button" data-act="cancel" data-t="${k}">Cancel</button>`
      : `<button type="button" data-act="learn" data-t="${k}" aria-label="${m ? 'Change' : 'Learn'} control for ${esc(title)}">${m ? 'Change' : 'Learn'}</button>${m ? `<button type="button" class="x" data-act="unmap" data-t="${k}" aria-label="Remove control for ${esc(title)}"><svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M1 1l8 8M9 1L1 9"/></svg></button>` : ''}`;
    return `<div class="tile ${m ? 'has' : ''} ${mine ? 'learn' : ''}" style="--c:${c}" data-tile="${k}">${mid}<div><div class="n">${esc(title)}</div><div class="b ${m || mine ? '' : 'none'}">${mine ? (got ? '' : '<span class="cd"></span>') : m ? esc(control(m)) : 'No control'}</div></div><div class="acts">${acts}</div></div>`;
  }
  function paintMidi(s) {
    const i = s.inputs.midi, L = i.learn, dev = info.settings.midi.device;
    const list = info.midi_devices.map(d => [d, d]);
    if (dev && !info.midi_devices.includes(dev)) list.push([dev, `${dev}, not connected`]);
    if (!dev) list.unshift(['', list.length ? 'Choose a device' : 'No device connected']);
    options($('suMidiDev'), list, dev);
    const m = i.last_message;
    text($('suMidiLast'), !m ? '--' : m.kind === 'other' ? `Other, ch ${m.channel}` : `${m.kind === 'cc' ? 'CC' : 'Note'} ${m.number}, ch ${m.channel}, ${m.kind === 'note_off' ? 'off' : m.value}`);
    // Tiles: rebuilt only when a control, a cue or the learn step changes.
    const key = JSON.stringify([s.cues.map(c => [c.id, c.label, c.pattern]), i.mappings, L.state, L.target, L.captured, L.also_used_by]);
    if (tiles !== key) {
      tiles = key;
      tilesOf = {};
      const f = document.activeElement, had = f && f.dataset && root.contains(f) && f.dataset.act ? [f.dataset.t, f.dataset.act] : null;
      $('suCues').innerHTML = [...s.cues].sort((a, b) => a.id - b.id).map(c => tile({ kind: 'cue', id: c.id }, `${c.id} ${c.label}`, A.color(c.pattern), A.glyph(c.pattern), s)).join('');
      $('suSide').innerHTML = tile({ kind: 'gain' }, 'Level', '#ff4fd8', `<div class="lv">${A.ladder()}${A.ladder()}</div>`, s)
        + tile({ kind: 'blackout' }, 'Blackout', '#ff5a48', A.icon('off', '#ff5a48'), s)
        + tile({ kind: 'disarm' }, 'Disarm', '#ffb937', A.icon('power', '#ffb937'), s)
        + tile({ kind: 'tap_tempo' }, 'Tap tempo', '#35d3ea', A.icon('tap', '#35d3ea'), s)
        + tile({ kind: 'timeline_go' }, 'Timeline GO', '#2fe08c', A.icon('go', '#2fe08c'), s)
        + tile({ kind: 'timeline_back' }, 'Timeline BACK', '#a77bff', A.icon('back', '#a77bff'), s);
      if (had) { const box = root.querySelector(`[data-tile="${had[0]}"]`), b = box && (box.querySelector(`[data-act="${had[1]}"]`) || box.querySelector('.acts button')); if (b) b.focus(); }
    }
    const can = i.connected && L.state === 'idle';
    for (const b of root.querySelectorAll('[data-act="learn"]')) { if (b.disabled === can) b.disabled = !can; b.title = i.connected ? '' : 'Turn MIDI on and connect a device to learn a control.'; }
    for (const l of $('suSide').querySelectorAll('.lv .hw-lad')) A.setLadder(l, i.enabled ? i.gain * 100 : 0);
    const lv = root.querySelector('[data-tile="gain"] .b');
    if (lv && L.state === 'idle') {
      const g = i.mappings.find(x => x.target.kind === 'gain');
      if (g) text(lv, i.pickup_at != null ? `Move to ${pct(i.pickup_at)} to pick up` : control(g));
      lv.classList.toggle('warn', !!g && i.pickup_at != null);
    }
    const cd = root.querySelector('.cd');
    if (cd && L.remaining_ms != null) text(cd, `${Math.ceil(L.remaining_ms / 1000)} s left`);
    if (learning === 'listening' && L.state === 'idle') say('No control pressed. Nothing changed.');
    learning = L.state;
  }
  $('suMidiDev').addEventListener('change', async e => {
    const d = e.target.value, title = 'Change the MIDI device?';
    const first = info.settings.midi.enabled ? await mayRaise('midi', title, 'MIDI') : {};
    if (await withApproval(first, title, 'MIDI', approved => save('midi', { device: d, approved }))) say(d ? `MIDI device: ${d}` : 'No MIDI device.');
    else paint();
  });
  async function onTile(e) {
    const b = e.target.closest('[data-act]');
    if (!b) return;
    const t = tilesOf[b.dataset.t], s = S();
    try {
      if (b.dataset.act === 'learn') await call('/api/midi/learn', { action: 'start', target: t });
      else if (b.dataset.act === 'cancel') { learning = null; await call('/api/midi/learn', { action: 'cancel' }); }
      else if (b.dataset.act === 'save') { learning = null; await call('/api/midi/learn', { action: 'confirm' }); say(`${nameOf(t, s)} has a MIDI control.`); }
      else {
        const title = 'Remove the Level control?', unmap = more => call('/api/midi/unmap', { target: t, ...more }).catch(err => { if (err.light) return err.light; throw err; });
        if (!await (t.kind === 'gain' ? withApproval(await mayRaise('midi', title, 'MIDI'), title, 'MIDI', approved => unmap({ approved })) : unmap())) return;
        say(`${nameOf(t, s)} has no MIDI control now.`);
      }
    } catch (err) { failed.midi = err.message; paint(); }
  }
  // From a pad's menu: open the MIDI page and listen for a control for it.
  async function learn(target) {
    open('midi');
    try { await call('/api/midi/learn', { action: 'start', target }); } catch (err) { failed.midi = err.message; paint(); }
  }
  $('suCues').addEventListener('click', onTile);
  $('suSide').addEventListener('click', onTile);

  // ---------- Watch page ----------
  // The first real network is the likely one until the operator picks another.
  const watchNow = () => draft.watch || {
    network: info.settings.watch.network || (info.networks.find(n => !/^127\./.test(n.address)) || { address: '' }).address,
    port: info.settings.watch.port,
  };
  let codeSeen = false;
  const editWatch = (k, v) => { draft.watch = { ...watchNow(), [k]: v }; paint(); };
  function paintWatch(s) {
    const i = s.inputs.watch, w = watchNow(), set = info.settings.watch, p = num(w.port), ok = p >= 1024 && p <= 65535;
    const nets = info.networks.map(n => [n.address, `${/^127\./.test(n.address) ? 'This computer only' : n.name} ${n.address}`]);
    if (w.network && !nets.some(n => n[0] === w.network)) nets.push([w.network, `${w.network}, not connected`]);
    if (!w.network) nets.unshift(['', 'No network']);
    options($('suWatchNet'), nets, w.network);
    field($('su_watch_port'), w.port);
    $('su_watch_port').classList.toggle('bad', !ok);
    $('su_watch_port').setAttribute('aria-invalid', String(!ok));
    text($('su_watch_hint'), ok ? 'Only phones paired here can send commands.' : 'Use a port from 1024 to 65535.');
    $('su_watch_hint').classList.toggle('bad-t', !ok);
    text($('suWatchAt'), i.address || '--');
    paintForm('watch', !!draft.watch && (w.network !== set.network || String(w.port) !== String(set.port)), ok && !!w.network);
    $('suWatchAdd').disabled = !i.address || i.pairing_ms != null;
    $('suWatchAdd').title = i.address ? '' : 'Turn the watch remote on first.';
    // The engine's next answer after "Add a watch" can predate the code.
    if (i.pairing_ms != null) { codeSeen = true; text($('suPairLeft'), `${Math.ceil(i.pairing_ms / 1000)} s left`); } else if (codeSeen) $('suQr').replaceChildren();
    show($('suPair'), !!$('suQr').firstChild);
    show($('suPhonesEmpty'), !i.phones.length);
    const html = i.phones.map(d => `<tr><td>${esc(d.name)}</td><td>Paired ${esc(new Date(d.paired_at_ms).toLocaleDateString())}</td><td>${d.seen_age_ms == null ? 'Not heard from since Laser Live started' : `Last heard ${age(d.seen_age_ms - d.seen_age_ms % 1000)}`}</td><td class="r"><button type="button" data-phone="${esc(d.id)}" aria-label="Remove ${esc(d.name)}">Remove</button></td></tr>`).join('');
    if ($('suPhones').dataset.h !== html) {
      const f = document.activeElement, id = f && f.dataset && f.dataset.phone;
      $('suPhones').dataset.h = html;
      $('suPhones').innerHTML = html;
      const b = id && $('suPhones').querySelector(`[data-phone="${id}"]`);
      if (b) b.focus();
    }
  }
  $('suWatchNet').addEventListener('change', e => editWatch('network', e.target.value));
  $('su_watch_port').addEventListener('input', e => editWatch('port', e.target.value));
  $('su_watch_revert').onclick = () => { draft.watch = null; failed.watch = ''; $('su_watch_port').value = info.settings.watch.port; paint(); };
  $('su_watch_apply').onclick = async () => {
    const w = watchNow();
    if (await save('watch', { network: w.network, port: num(w.port) })) { draft.watch = null; paint(); say('Watch settings applied.'); }
  };
  $('suWatchAdd').onclick = async () => {
    try {
      const { qr } = await call('/api/remote', { action: 'pair' });
      codeSeen = false;
      text($('suPairLeft'), '');
      $('suQr').innerHTML = LCQr.svg(qr);
      failed.watch = '';
    } catch (e) { failed.watch = e.message; }
    paint();
  };
  const stopPairing = () => { $('suQr').replaceChildren(); return call('/api/remote', { action: 'cancel' }).catch(() => {}); };
  $('suPairStop').onclick = stopPairing;
  $('suPhones').addEventListener('click', async e => {
    const b = e.target.closest('[data-phone]');
    if (!b) return;
    const phone = S().inputs.watch.phones.find(p => p.id === b.dataset.phone);
    if (!phone || await ask(`Remove ${phone.name}?`, 'Its watch stops working at once. To use it again, add it again.', [{ label: 'Remove', value: 'go', cls: 'go' }, { label: 'Cancel', value: 'no', focus: true }]) !== 'go') return;
    try { await call('/api/remote', { action: 'remove', id: phone.id }); say(`${phone.name} removed.`); } catch (err) { failed.watch = err.message; paint(); }
  });

  // ---------- Notices (C13) ----------
  function notice(n, s) {
    const i = s.inputs[n];
    if (failed[n]) return ['err', failed[n], false];
    if (i.status === 'error') return ['err', i.error, true];
    if (n === 'dmx') {
      if (i.status === 'lost') return ['warn', `Signal lost ${age(i.signal_age_ms)}. Output is dark. It disarms after 10 s without a signal.${i.other_universe != null ? ` Universe ${i.other_universe} is still arriving.` : ''}`];
      if (i.status === 'two_senders') return ['warn', 'Two desks send to this universe. Laser Live follows the first one. Turn one off.'];
      if (i.short_packet) return ['warn', 'The desk sends too few channels for this start address. Lower the address or send all 512.'];
      if (i.status === 'waiting') return ['info', i.other_universe != null ? `Universe ${i.other_universe} is arriving, but Laser Live listens to universe ${info.settings.dmx.universe}. Output stays dark.` : 'Output stays dark until the desk sends a signal.'];
    }
    if (n === 'midi') {
      if (i.status === 'unplugged') return ['warn', `${i.source} is unplugged. It reconnects by itself when you plug it back in.`];
      if (i.status === 'off' && info.midi_devices_error) return ['info', info.midi_devices_error];
    }
    if (n === 'watch' && i.address && !info.networks.some(x => i.address.startsWith(`${x.address}:`))) return ['warn', 'This computer has a new network address. Turn Watch off and on, then change the address in the phone app.'];
    if (info.from_flags.includes(n)) return ['info', 'Set on the command line for this session. A change here is saved and replaces it.'];
    return null;
  }

  // ---------- Paint ----------
  function paint() {
    const s = S();
    if (!page || !s) return;
    if (!isInput(page)) { paintSystem(s); return; }
    if (!info || !s.inputs) return;
    const sw = $(`su_${page}_on`), on = info.settings[page].enabled;
    sw.setAttribute('aria-checked', String(on));
    text(sw, busy[page] ? 'Working' : on ? 'On' : 'Off');
    sw.disabled = busy[page];
    paintLamp($(`su_${page}_lamp`), page, true);
    const n = notice(page, s), box = $(`su_${page}_note`);
    show(box, !!n);
    if (n) { box.dataset.k = n[0]; text(box.firstElementChild, n[1]); show(box.lastElementChild, !!n[2]); }
    ({ osc: paintOsc, dmx: paintDmx, midi: paintMidi, watch: paintWatch })[page](s);
  }
  for (const n of Object.keys(NAME)) {
    $(`su_${n}_on`).onclick = () => { if (info) turn(n, !info.settings[n].enabled); };
    // Try again sends the change that failed, so it asks like the switch does.
    $(`su_${n}_note`).lastElementChild.onclick = () => (n === 'dmx' ? turn(n, true) : save(n, { enabled: true }));
  }

  // Radio rows: arrows move and choose, Tab leaves.
  function radios(id, pick) {
    const row = $(id);
    row.addEventListener('click', e => { const b = e.target.closest('button'); if (b) pick(b.dataset.v); });
    row.addEventListener('keydown', e => {
      const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key], all = [...row.children], at = all.indexOf(document.activeElement);
      if (!d || at < 0) return;
      e.preventDefault();
      const b = all[(at + d + all.length) % all.length];
      pick(b.dataset.v); b.focus();
    });
  }
  radios('su_osc_tab', setTab);
  radios('su_dmx_proto', v => editDmx('protocol', v));

  // ---------- Signal traces: real samples only ----------
  const trace = { osc: [], dmx: [], midi: [] };
  let lastMidi = 0, lastOsc = 0;
  function sample(s) {
    const d = s.inputs.dmx, m = s.inputs.midi.last_message, at = m ? Date.now() - s.inputs.midi.last_message_age_ms : 0;
    trace.dmx.push(d.status === 'receiving' || d.status === 'two_senders' ? (d.channels ? d.channels[1] / 255 : d.gain) : null);
    const osc = s.inputs.osc.messages[0];
    trace.osc.push(osc && osc.id !== lastOsc ? (osc.ok ? 1 : 0.4) : null);
    if (osc) lastOsc = osc.id;
    const hit = m && at > lastMidi + 40;
    if (hit) lastMidi = at;
    trace.midi.push(hit ? (m.value == null ? 0.15 : 0.15 + 0.85 * m.value / 127) : null);
    for (const k of ['osc', 'dmx', 'midi']) if (trace[k].length > 90) trace[k].shift();
  }
  function drawTrace(cv, vals, c) {
    const r = window.devicePixelRatio || 1, w = Math.round(cv.clientWidth * r), h = Math.round(cv.clientHeight * r);
    if (!w || !h) return;
    if (cv.width !== w) cv.width = w;
    if (cv.height !== h) cv.height = h;
    const x = cv.getContext('2d'), step = 6 * r, n = Math.floor(w / step);
    x.clearRect(0, 0, w, h);
    for (let i = 0; i < n; i++) {
      const v = vals[vals.length - n + i];
      const a = v == null ? 0.05 : Math.max(0.05, v);
      x.fillStyle = v == null ? '#2b313d' : c;
      x.fillRect(i * step, h - h * a, 4 * r, h * a);
    }
  }

  // ---------- Live output while Setup covers the preview ----------
  function drawLive(s) {
    const cv = $('suLive'), on = lit();
    show(cv, on);
    if (!on || still.matches && cv.dataset.done === String(s.active_cue)) return;
    cv.dataset.done = String(s.active_cue);
    const x = cv.getContext('2d'), w = cv.width, h = cv.height, r = Math.min(w, h) / 2 - 6, pts = s.preview || [];
    x.fillStyle = '#040507';
    x.fillRect(0, 0, w, h);
    x.lineWidth = 2.5; x.lineCap = 'round';
    for (let i = 1; i < pts.length; i++) {
      const a = pts[i - 1], b = pts[i];
      if (!b.lit) continue;
      const peak = Math.max(b.r, b.g, b.b, 1);
      x.strokeStyle = `rgb(${255 * b.r / peak | 0},${255 * b.g / peak | 0},${255 * b.b / peak | 0})`;
      x.beginPath(); x.moveTo(w / 2 + a.x * r, h / 2 - a.y * r); x.lineTo(w / 2 + b.x * r, h / 2 - b.y * r); x.stroke();
    }
  }

  // ---------- Open, close, tick ----------
  const phone = matchMedia('(max-width: 899px), (orientation: portrait) and (max-width: 1100px)');
  function floor() {
    // On a phone Setup covers everything except the output bar.
    const dock = document.querySelector('.rack .dock');
    root.style.setProperty('--su-floor', phone.matches && dock ? `${dock.offsetHeight}px` : '0px');
  }
  function open(n) {
    if (POP) { LCPanels.say({ t: 'setup', page: n }); return; } // Setup is in the main window
    const from = document.activeElement;
    if (!page && from && !root.contains(from)) open.back = from;
    if (n !== page) { draft.osc = draft.dmx = draft.watch = null; failed.osc = failed.dmx = failed.midi = failed.watch = ''; leave(); }
    page = n;
    root.hidden = false;
    floor();
    for (const el of root.querySelectorAll('.su-page')) show(el, el.dataset.for === n);
    for (const b of root.querySelectorAll('nav button')) { if (b.dataset.page === n) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current'); }
    if (n === 'about' && !about) call('/api/flight').then(f => { about = f; paint(); }).catch(() => {});
    paint();
    refresh();
    root.querySelector(`[data-for="${n}"] h2`).focus({ preventScroll: true });
    document.dispatchEvent(new CustomEvent('lc-setup', { detail: n }));
  }
  function close() {
    if (!page) return;
    leave();
    page = null;
    draft.osc = draft.dmx = draft.watch = null;
    root.hidden = true;
    if (open.back && open.back.isConnected) open.back.focus({ preventScroll: true });
    open.back = null;
  }
  // A pairing code or a MIDI learn ends with its page.
  function leave() {
    stopLearn();
    if (page === 'watch' && $('suQr').firstChild) stopPairing();
  }
  function stopLearn() {
    const s = S();
    if (page !== 'midi' || !s || !s.inputs || s.inputs.midi.learn.state === 'idle') return;
    learning = null;
    call('/api/midi/learn', { action: 'cancel' }).catch(() => {});
  }
  root.addEventListener('click', e => {
    if (e.target.closest('.su-close')) close();
    const b = e.target.closest('nav [data-page]');
    if (b) open(b.dataset.page);
  });
  document.querySelectorAll('[data-input-lamp]').forEach(b => { b.onclick = () => open(b.dataset.inputLamp); });
  // Browse, the Video studio and the text and motion editors use the same space: the last one opened shows.
  for (const id of ['mediaBrowser', 'studio', 'textEd', 'motionEd']) {
    const el = $(id);
    if (el) new MutationObserver(() => { if (!el.hidden) close(); }).observe(el, { attributes: true, attributeFilter: ['hidden'] });
  }
  window.addEventListener('resize', () => { if (page) floor(); });

  // ---------- The Inputs panel: the same lamps and traces, small ----------
  const small = $('panelInputs');
  small.innerHTML = TRACED.map(n => `<button type="button" data-in="${n}" title="Open ${NAME[n]} setup"><b>${NAME[n]}</b><canvas aria-hidden="true"></canvas><span class="hw-lamp" data-l="off"></span></button>`).join('');
  small.addEventListener('click', e => { const b = e.target.closest('button'); if (b) open(b.dataset.in); });
  function watch(lost) {
    if (!LCPanels.visible('inputs')) return;
    for (const b of small.children) {
      const n = b.dataset.in;
      paintLamp(b.lastElementChild, n, true);
      if (!lost) drawTrace(b.children[1], trace[n], COLOR[n]);
    }
  }

  let ticks = 0;
  setInterval(() => {
    const s = S();
    if (document.hidden || !s || !s.inputs) return;
    document.querySelectorAll('[data-input-lamp] .hw-lamp').forEach(el => paintLamp(el, el.parentElement.dataset.inputLamp));
    const lost = LCLink.lost();
    root.classList.toggle('lost', lost);
    if (lost) paintLost(); else { paintChain(); sample(s); }
    watch(lost);
    if (!page) return;
    root.querySelectorAll('nav [data-lamp]').forEach(el => { const [l] = lamp(el.dataset.lamp); if (el.dataset.l !== l) el.dataset.l = l; });
    if (lost) { for (const n of Object.keys(NAME)) paintLamp($(`su_${n}_lamp`), n, true); return; }
    paint();
    drawLive(s);
    if (!still.matches) {
      if (page === 'dmx') drawTrace($('suDmxTrace'), trace.dmx, COLOR.dmx);
      if (page === 'midi') drawTrace($('suMidiTrace'), trace.midi, COLOR.midi);
    }
    if (++ticks % 30 === 0) refresh(); // devices and networks come and go
  }, 100);

  setTab('mon');
  window.LCSay = say;
  window.LCSetup = { open, close, learn, copy, lamp, get page() { return page; } };
})();

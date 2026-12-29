// Engine link, unconfirmed stops and in-page questions (UX audit 12-23,
// findings 1 and 3). Loaded before the console script, which reports every
// /api/state answer here. Display only: it never sends, blocks or repeats an
// output command.
(() => {
  const $ = id => document.getElementById(id);
  const LOST_MS = 1000;    // no answer for this long, over at least two tries
  const CONFIRM_MS = 1000; // a stop not confirmed by then says so

  // ---------- Is the engine answering? ----------
  // Counts failed tries from the first one, not the time since the last good
  // answer: a background tab polls rarely and must not raise a false alarm.
  let misses = 0, missSince = 0, lost = false;
  function seen() {
    misses = 0;
    if (!lost) return;
    lost = false;
    delete document.body.dataset.engine;
    paintBanner();
  }
  function missed(startedAt) {
    if (!misses++) missSince = startedAt;
    if (!lost && misses >= 2 && performance.now() - missSince >= LOST_MS) lost = true;
    if (lost) paintLost();
  }
  // The last state is history now. Nothing on screen may present it as live.
  function paintLost() {
    document.body.dataset.engine = 'lost';
    const pill = $('statePill');
    pill.textContent = 'No answer';
    pill.className = 'pill pill-lost';
    $('stageMsgHead').textContent = 'Engine not answering';
    $('stageMsgSub').textContent = 'Laser state unknown';
    $('wdStat').textContent = 'Unknown';
    for (const id of ['hbDot', 'wdStat']) { $(id).classList.add('tripped'); $(id).classList.remove('late'); }
    $('wdCell').classList.remove('warn');
    $('wdCell').classList.add('fault');
    $('wdCell').title = 'The engine is not answering, so its watchdog cannot be read.';
    $('lmState').textContent = 'Unknown';
    paintBanner();
  }

  // ---------- Blackout and Disarm that were not confirmed ----------
  const DONE = { Blackout: s => s !== 'laser_on', Disarm: s => s === 'disarmed' };
  // Each open warning keeps the place of its last try in the order things were
  // sent. An answer to a request sent before that try can predate the light, so
  // it proves nothing about the stop and must not take the warning down (T270).
  const open = new Map();
  let order = 0;
  const sending = () => ++order;
  function unconfirmed(name, sent) {
    open.set(name, Math.max(sent, open.get(name) || 0));
    paintBanner();
  }
  // Returns the new state, or null when the engine did not take it. The slow
  // request is left running: it may still land.
  async function stop(name, send) {
    const sent = sending();
    const late = setTimeout(() => unconfirmed(name, sent), CONFIRM_MS);
    try {
      const next = await send();
      settle(next, sent);
      return next;
    } catch (_) {
      unconfirmed(name, sent);
      return null;
    } finally {
      clearTimeout(late);
    }
  }
  // An answer from the engine that already shows the stop clears its warning,
  // when its request went out with or after the stop. `sent` is from sending().
  function settle(s, sent) {
    let changed = false;
    for (const [name, tried] of open) if (sent >= tried && DONE[name](s.output_state)) changed = open.delete(name) || changed;
    if (changed) paintBanner();
  }

  // ---------- Answers that arrive late or out of order ----------
  // An answer to a request that went out before the page heard that the light is
  // on can predate the light. It must not take the lit state off the page: the
  // rest of it is used, and the next answer sent after that settles it. So a
  // page can say lit for one poll too long, never dark while an old answer lands.
  let litAt = 0;
  function inOrder(next, sent, wasLit) {
    if (!next || !next.output_state) return next;
    if (next.output_state === 'laser_on') {
      if (!wasLit) litAt = sending();
      return next;
    }
    return sent < litAt ? { ...next, output_state: 'laser_on' } : next;
  }
  // Laser on requests with no answer yet. The light may already be on.
  let lighting = 0;
  async function light(send) {
    lighting++;
    try { return await send(); } finally { lighting--; }
  }

  function paintBanner() {
    const box = $('linkWarn');
    const head = open.size ? `${[...open.keys()].join(' and ')} not confirmed. Press the E-stop.` : lost ? 'Engine not answering. Laser state unknown.' : '';
    const sub = !head ? '' : open.size ? (lost ? 'The engine is not answering.' : 'The engine has not confirmed it.') : 'If the laser may be on, press the E-stop.';
    if ($('linkWarnHead').textContent !== head) $('linkWarnHead').textContent = head;
    if ($('linkWarnSub').textContent !== sub) $('linkWarnSub').textContent = sub;
    box.hidden = !head;
  }

  // ---------- Questions that leave Blackout and Disarm working ----------
  // A modal dialog makes the whole page inert, the Blackout button included.
  // This opens it non-modal and makes everything else inert instead.
  const LIVE = '#btnBlackout, #btnDisarm';
  let held = [];
  function hold(root) {
    for (const el of root.children) {
      if (el.matches(LIVE) || el.tagName === 'DIALOG' || el.tagName === 'SCRIPT' || el.id === 'linkWarn' || el.inert) continue;
      if (el.querySelector(LIVE)) hold(el);
      else { el.inert = true; held.push(el); }
    }
  }
  function openDialog(dlg) {
    if (!held.length) hold(document.body);
    document.body.dataset.asking = 'on';
    dlg.show();
  }
  function closeDialog(dlg) {
    held.forEach(el => { el.inert = false; });
    held = [];
    delete document.body.dataset.asking;
    if (dlg.open) dlg.close(); // after inert is gone, so focus can go back
  }

  window.LCLink = { seen, missed, lost: () => lost, repaint: () => { if (lost) paintLost(); }, sending, stop, settle, inOrder, light, lighting: () => lighting > 0, openDialog, closeDialog };
})();

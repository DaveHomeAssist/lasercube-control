// Armed reminder (T280). Blackout keeps the laser armed, so the header counts
// how long it has been armed with the laser off, and a note says so after a
// while. A reminder only: it never disarms, blocks or repeats an output command.
// Its Disarm button presses the console's own.
(function () {
  'use strict';
  if (document.documentElement.dataset.pop) return; // the main window has the safety bar
  const $ = id => document.getElementById(id);
  const opt = { after: 5 * 60000 }; // dark this long, and again this long after Keep armed
  let last = 0, due = 0;

  const two = n => String(n).padStart(2, '0');
  function clock(ms) {
    const s = Math.floor(ms / 1000), h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60;
    return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
  }
  function words(ms) {
    const m = Math.floor(ms / 60000);
    return m < 1 ? 'less than a minute' : m === 1 ? '1 minute' : `${m} minutes`;
  }
  const put = (id, v) => { if ($(id).textContent !== v) $(id).textContent = v; };

  function tick() {
    const s = typeof state === 'undefined' ? null : state;
    // An engine that does not answer has its own, louder warning (link.js).
    const armed = !!s && s.output_state === 'armed' && !LCLink.lost();
    const ms = armed ? Number(s.output_state_ms) || 0 : 0;
    if (!armed || ms < last) due = 0; // disarmed, lit or armed anew: start over
    last = ms;
    $('armedFor').hidden = !armed;
    $('armedNote').hidden = !armed || ms < Math.max(due, opt.after);
    if (!armed) return;
    put('armedFor', clock(ms));
    put('armedNoteText', `Still armed. Laser off for ${words(ms)}.`);
  }
  $('armedNoteKeep').onclick = () => { due = last + opt.after; tick(); };
  $('armedNoteDisarm').onclick = () => $('btnDisarm').click();
  setInterval(tick, 250);
  tick();
  window.LCRemind = opt;
})();

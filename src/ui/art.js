// Drawn marks for the console: 24 px line icons, cue artwork, the output ring
// and segment meters (menu system spec, section 5). Markup only, no engine calls.
(function () {
  'use strict';
  const ICONS = {
    osc: 'M3 12h3l2-6 4 13 3-9 2 4h4',
    dmx: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M8 10v.01M16 10v.01M9 15v.01M15 15v.01M12 7.5v.01',
    midi: 'M3 5h18v14H3zM8 5v14M13 5v14M17.5 5v14M6.5 5v8h3V5M11.5 5v8h3V5',
    watch: 'M7 7h10v10H7zM9 7l.6-4h4.8L15 7M9 17l.6 4h4.8L15 17M12 10v2.5h2',
    cube: 'M12 3 4 7v10l8 4 8-4V7zM4 7l8 4 8-4M12 11v10',
    diag: 'M4 20V10M9 20V4M14 20v-8M19 20V7',
    log: 'M5 4h14v16H5zM8 8h8M8 12h8M8 16h5',
    report: 'M12 4 3 20h18zM12 10v4M12 17v.01',
    keys: 'M3 7h18v11H3zM6.5 11v.01M10 11v.01M14 11v.01M17.5 11v.01M8 14.5h8',
    about: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 11v5M12 8v.01',
    open: 'M3 6h6l2 2h10v11H3zM3 11h18',
    save: 'M4 4h13l3 3v13H4zM8 4v5h7V4M7 20v-7h10v7',
    out: 'M12 15V4M8 8l4-4 4 4M4 14v6h16v-6',
    inn: 'M12 4v11M8 11l4 4 4-4M4 14v6h16v-6',
    media: 'M3 4h8v7H3zM13 4h8v7h-8zM3 13h8v7H3zM13 13h8v7h-8z',
    film: 'M3 5h18v14H3zM7 5v14M17 5v14M3 10h4M3 14h4M17 10h4M17 14h4',
    text: 'M5 6V4h14v2M12 4v16M9 20h6',
    motion: 'M4 18c4 0 4-12 9-12M13 6l-3-2M13 6l-2 3M17 14l3 3-3 3-3-3z',
    pads: 'M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z',
    time: 'M3 7h9v4H3zM9 14h12v4H9zM12 3v18',
    move: 'M12 3v18M3 12h18M9 6l3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3',
    jump: 'M4 18 9 7M15 17l5-11M10 9l1 1M13 13l1 1',
    pop: 'M10 5H4v15h15v-6M14 4h6v6M20 4l-9 9',
    reset: 'M5 12a7 7 0 1 0 2-5M5 4v4h4',
    light: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8M12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2',
    plug: 'M9 3v5M15 3v5M6 8h12v4a6 6 0 0 1-12 0zM12 18v3',
    unplug: 'M9 3v5M15 3v5M6 8h12v4a6 6 0 0 1-12 0zM12 18v3M4 20 20 4',
    level: 'M6 4v16M12 4v16M18 4v16M4 14h4M10 8h4M16 12h4',
    geo: 'M4 8V4h4M16 4h4v4M20 16v4h-4M8 20H4v-4M9 9h6v6H9z',
    zone: 'M4 4h16v16H4zM4 15h16M7 18l3-3M13 18l3-3',
    color: 'M9 4a5 5 0 1 0 0 10A5 5 0 0 0 9 4M15 4a5 5 0 1 1 0 10M12 9a5 5 0 1 0 0 11 5 5 0 0 0 0-11',
    deck: 'M3 5h18v14H3zM6 8h2v2H6zM11 8h2v2h-2zM16 8h2v2h-2zM6 14h2v2H6zM11 14h2v2h-2zM16 14h2v2h-2z',
    power: 'M12 3v9M7 6a8 8 0 1 0 10 0',
    bolt: 'M13 3 5 14h6l-1 7 8-11h-6z',
    shut: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 3l3 9M21 12l-9 3M12 21l-3-9M3 12l9-3',
    drop: 'M12 3c4 5 6 8 6 11a6 6 0 0 1-12 0c0-3 2-6 6-11z',
    size: 'M4 14v6h6M20 10V4h-6M4 20l7-7M20 4l-7 7',
    px: 'M3 12h18M7 8l-4 4 4 4M17 8l4 4-4 4',
    py: 'M12 3v18M8 7l4-4 4 4M8 17l4 4 4-4',
    rot: 'M20 12a8 8 0 1 1-3-6M20 3v5h-5',
    speed: 'M4 18a9 9 0 1 1 16 0M12 14l4-5',
    audio: 'M4 10v4M8 6v12M12 9v6M16 4v16M20 10v4',
    fx: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16M12 12l4-5',
    none: 'M6 12h12',
    off: 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M6 6l12 12',
    tap: 'M12 4v8M8 8l4 4 4-4M5 17h14',
    go: 'M6 5l9 7-9 7zM18 5v14',
    back: 'M18 5l-9 7 9 7zM6 5v14',
  };
  const icon = (name, color) => `<svg class="hw-i${color ? ' lit' : ''}" ${color ? `style="--c:${color}"` : ''} viewBox="0 0 24 24" aria-hidden="true"><path d="${ICONS[name] || ICONS.none}"/></svg>`;

  const line = (c, d) => `<path stroke="${c}" d="${d}"/>`;
  const poly = (n, r, a = 0) => 'M' + Array.from({ length: n }, (_, i) => {
    const t = a + (i / n) * 2 * Math.PI;
    return `${(30 + r * Math.cos(t)).toFixed(1)} ${(20 + r * Math.sin(t)).toFixed(1)}`;
  }).join('L') + 'Z';
  // The built-in patterns, in beam colors.
  const GLYPHS = {
    test_grid: line('#fff', 'M14 4h32') + line('#4c6fff', 'M14 36h32') + line('#ff5a3c', 'M14 4v32') + line('#2fe08c', 'M46 4v32') + line('#ffd84a', 'M30 12v16') + line('#35d3ea', 'M20 20h20'),
    circle: line('#ff5a4a', 'M30 4A16 16 0 0 1 43.9 28') + line('#2fe08c', 'M43.9 28A16 16 0 0 1 16.1 28') + line('#4c8dff', 'M16.1 28A16 16 0 0 1 30 4'),
    horizon_fan: ['#ff5a4a', '#ffb937', '#2fe08c', '#35d3ea', '#4c8dff'].map((c, i) => line(c, `M30 37 ${6 + i * 12} 5`)).join(''),
    tunnel: [17, 12, 7.5, 3.5].map((r, i) => line(['#4c8dff', '#35a3ff', '#35d3ea', '#8ff0ff'][i], poly(8, r, i * 0.2))).join(''),
    liquid_sheet: line('#2fe08c', 'M4 14c9-9 17 9 26 0s17-9 26 0') + line('#35d3ea', 'M4 21c9-9 17 9 26 0s17-9 26 0') + line('#4c8dff', 'M4 28c9-9 17 9 26 0s17-9 26 0'),
    polygon: line('#a77bff', poly(6, 16)) + line('#ff6fe0', poly(6, 9, 0.52)),
    rgb_bars: ['#ff5a4a', '#2fe08c', '#4c8dff'].map((c, i) => line(c, `M${12 + i * 13} 6h10v28h-10z`)).join(''),
    vector_text: line('#2fe08c', 'M8 11v18h9M22 29l6-18 6 18M24 23h8') + line('#35d3ea', 'M52 13c-4-3-11-2-11 3 0 6 11 3 11 9 0 5-8 5-12 2'),
    blank: line('#7d8798', 'M20 20h20M30 10v20'),
    clip: line('#a77bff', 'M10 7h40v26H10z') + line('#fff', 'M26 14l10 6-10 6z'),
    ilda_test: line('#ffb937', 'M12 6h36v28H12z') + line('#ff5a4a', 'M12 6l36 28') + line('#2fe08c', 'M48 6 12 34') + line('#4c8dff', poly(24, 8)),
  };
  GLYPHS.media = GLYPHS.clip;
  const COLORS = { test_grid: '#35d3ea', circle: '#2fe08c', horizon_fan: '#35d3ea', tunnel: '#4c9dff', liquid_sheet: '#ffb937', polygon: '#a77bff', rgb_bars: '#2fe08c', vector_text: '#4c9dff', blank: '#7d8798', clip: '#a77bff', media: '#a77bff', ilda_test: '#ffb937' };
  const glyph = pattern => `<svg class="hw-g" viewBox="0 0 60 40" aria-hidden="true">${GLYPHS[pattern] || GLYPHS.blank}</svg>`;
  const color = pattern => COLORS[pattern] || COLORS.blank;

  // A plain ring: it reads a level and has no pointer, so it never looks draggable.
  const START = -225, SWEEP = 270;
  const at = (r, a) => `${(60 + r * Math.cos(a * Math.PI / 180)).toFixed(1)} ${(60 + r * Math.sin(a * Math.PI / 180)).toFixed(1)}`;
  const arc = p => `M${at(47.5, START)}A47.5 47.5 0 ${SWEEP * p > 180 ? 1 : 0} 1 ${at(47.5, START + SWEEP * p)}`;
  function ring(el, unit) {
    const N = 44;
    el.classList.add('hw-ring');
    el.innerHTML = `<svg viewBox="0 0 120 120" aria-hidden="true">${Array.from({ length: N + 1 }, (_, i) => `<path class="tk" d="M${at(54, START + SWEEP * i / N)}L${at(i % 11 ? 58 : 60, START + SWEEP * i / N)}"/>`).join('')}<path class="well" d="${arc(1)}"/><path class="val" d=""/><circle cx="60" cy="60" r="41"/></svg><div><b>--</b><small>${unit}</small></div>`;
    const ticks = [...el.querySelectorAll('.tk')], val = el.querySelector('.val'), num = el.querySelector('b');
    let shown;
    // null means there is nothing to read, which is not the same as 0.
    return pct => {
      const v = pct == null ? null : Math.max(0, Math.min(100, Math.round(pct)));
      if (v === shown) return;
      shown = v;
      num.textContent = v == null ? '--' : String(v);
      val.setAttribute('d', v ? arc(v / 100) : '');
      ticks.forEach((t, i) => t.classList.toggle('on', !!v && i / N <= v / 100));
    };
  }

  const ladder = cls => `<span class="hw-lad ${cls || 'up'}" aria-hidden="true"><i></i></span>`;
  const setLadder = (el, pct) => {
    const v = Math.max(0, Math.min(100, pct || 0)).toFixed(1);
    if (el.dataset.v === v) return;
    el.dataset.v = v;
    el.firstElementChild.style.clipPath = el.classList.contains('h') ? `inset(0 ${100 - v}% 0 0)` : `inset(${100 - v}% 0 0 0)`;
  };

  window.LCArt = { icon, glyph, color, ring, ladder, setLadder };
})();

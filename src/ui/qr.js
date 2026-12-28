// A small QR code encoder (ISO/IEC 18004): bytes, error correction level M,
// versions 1 to 10, which holds 213 bytes. For the watch pairing code.
(() => {
  'use strict';
  // Per version: error bytes per block, then [blocks, data bytes] groups.
  const BLOCKS = [null, [10, [1, 16]], [16, [1, 28]], [26, [1, 44]], [18, [2, 32]], [24, [2, 43]], [16, [4, 27]], [18, [4, 31]], [22, [2, 38], [2, 39]], [22, [3, 36], [2, 37]], [26, [4, 43], [1, 44]]];
  const ALIGN = [null, [], [6, 18], [6, 22], [6, 26], [6, 30], [6, 34], [6, 22, 38], [6, 24, 42], [6, 26, 46], [6, 28, 50]];

  const EXP = [], LOG = [];
  for (let i = 0, x = 1; i < 255; i++) { EXP[i] = x; LOG[x] = i; x = x << 1 ^ (x & 128 ? 0x11d : 0); }
  const mul = (a, b) => (a && b ? EXP[(LOG[a] + LOG[b]) % 255] : 0);

  function errorBytes(data, n) {
    let gen = [1];
    for (let i = 0; i < n; i++) gen = [...gen, 0].map((c, k) => c ^ mul(k ? gen[k - 1] : 0, EXP[i]));
    const rest = [...data, ...Array(n).fill(0)];
    for (let i = 0; i < data.length; i++) { const f = rest[i]; for (let k = 0; k <= n; k++) rest[i + k] ^= mul(gen[k], f); }
    return rest.slice(data.length);
  }

  // All data and error bytes, interleaved between the blocks.
  function codewords(bytes, version) {
    const [ec, ...groups] = BLOCKS[version];
    const sizes = groups.flatMap(([n, len]) => Array(n).fill(len)), room = sizes.reduce((a, b) => a + b);
    const bits = [];
    const put = (v, n) => { for (let i = n - 1; i >= 0; i--) bits.push(v >> i & 1); };
    put(4, 4); put(bytes.length, version < 10 ? 8 : 16);
    bytes.forEach(b => put(b, 8));
    put(0, Math.min(4, room * 8 - bits.length));
    while (bits.length % 8) bits.push(0);
    const data = [];
    for (let i = 0; i < bits.length; i += 8) data.push(parseInt(bits.slice(i, i + 8).join(''), 2));
    for (let i = 0; data.length < room; i++) data.push(i % 2 ? 0x11 : 0xec);
    let at = 0;
    const blocks = sizes.map(len => data.slice(at, at += len)), errors = blocks.map(b => errorBytes(b, ec));
    const weave = list => Array.from({ length: Math.max(...list.map(b => b.length)) }, (_, i) => list.filter(b => i < b.length).map(b => b[i])).flat();
    return [...weave(blocks), ...weave(errors)];
  }

  const MASKS = [(x, y) => (x + y) % 2, (x, y) => y % 2, x => x % 3, (x, y) => (x + y) % 3, (x, y) => ((y >> 1) + Math.floor(x / 3)) % 2,
    (x, y) => x * y % 2 + x * y % 3, (x, y) => (x * y % 2 + x * y % 3) % 2, (x, y) => ((x + y) % 2 + x * y % 3) % 2];

  // BCH remainder for the format and version areas.
  function bch(v, bits, poly, top) {
    let r = v << bits;
    for (let i = top; i >= bits; i--) if (r >> i & 1) r ^= poly << (i - bits);
    return v << bits | r;
  }

  function penalty(m) {
    const n = m.length;
    let score = 0, dark = 0;
    for (const get of [(a, b) => m[a][b], (a, b) => m[b][a]]) for (let a = 0; a < n; a++) {
      let run = 0, line = '';
      for (let b = 0; b < n; b++) {
        const v = get(a, b);
        run = b && v === get(a, b - 1) ? run + 1 : 1;
        if (run === 5) score += 3; else if (run > 5) score++;
        line += v;
      }
      for (let i = 0; i + 11 <= n; i++) { const s = line.slice(i, i + 11); if (s === '10111010000' || s === '00001011101') score += 40; }
    }
    for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) {
      dark += m[y][x];
      if (x && y && m[y][x] === m[y - 1][x] && m[y][x] === m[y][x - 1] && m[y][x] === m[y - 1][x - 1]) score += 3;
    }
    return score + Math.floor(Math.abs(dark * 20 / (n * n) - 10)) * 10;
  }

  function matrix(textIn) {
    const bytes = [...new TextEncoder().encode(textIn)];
    const version = BLOCKS.findIndex((b, v) => b && b.slice(1).reduce((a, [n, len]) => a + n * len, 0) * 8 >= 4 + (v < 10 ? 8 : 16) + bytes.length * 8);
    if (version < 0) throw new Error('Too long for a pairing code');
    const n = 17 + version * 4;
    const m = Array.from({ length: n }, () => Array(n).fill(0)), fixed = Array.from({ length: n }, () => Array(n).fill(false));
    const set = (x, y, v) => { if (x >= 0 && y >= 0 && x < n && y < n) { m[y][x] = v ? 1 : 0; fixed[y][x] = true; } };
    for (let i = 0; i < n; i++) { set(i, 6, i % 2 === 0); set(6, i, i % 2 === 0); }
    for (const [cx, cy] of [[3, 3], [n - 4, 3], [3, n - 4]]) for (let y = -4; y <= 4; y++) for (let x = -4; x <= 4; x++) { const d = Math.max(Math.abs(x), Math.abs(y)); set(cx + x, cy + y, d !== 2 && d !== 4); }
    const al = ALIGN[version], last = al[al.length - 1];
    for (const cx of al) for (const cy of al) if (!((cx === 6 && (cy === 6 || cy === last)) || (cy === 6 && cx === last))) for (let y = -2; y <= 2; y++) for (let x = -2; x <= 2; x++) set(cx + x, cy + y, Math.max(Math.abs(x), Math.abs(y)) !== 1);
    if (version >= 7) { const v = bch(version, 12, 0x1f25, 17); for (let i = 0; i < 18; i++) { const a = n - 11 + i % 3, b = Math.floor(i / 3); set(a, b, v >> i & 1); set(b, a, v >> i & 1); } }
    const format = mask => {
      const f = bch(mask, 10, 0x537, 14) ^ 0x5412; // level M is 00
      for (let i = 0; i < 15; i++) {
        const v = f >> i & 1;
        if (i < 6) set(8, i, v); else if (i < 8) set(8, i + 1, v); else if (i === 8) set(7, 8, v); else set(14 - i, 8, v);
        if (i < 8) set(n - 1 - i, 8, v); else set(8, n - 15 + i, v);
      }
      set(8, n - 8, 1);
    };
    format(0);
    const words = codewords(bytes, version);
    let at = 0;
    for (let right = n - 1, up = true; right > 0; right -= 2, up = !up) {
      if (right === 6) right--;
      for (let i = 0; i < n; i++) for (const x of [right, right - 1]) {
        const y = up ? n - 1 - i : i;
        if (!fixed[y][x]) { m[y][x] = at >> 3 < words.length ? words[at >> 3] >> (7 - at % 8) & 1 : 0; at++; }
      }
    }
    let best = null;
    MASKS.forEach((hit, k) => {
      format(k);
      const t = m.map((row, y) => row.map((v, x) => (!fixed[y][x] && hit(x, y) === 0 ? v ^ 1 : v)));
      const p = penalty(t);
      if (!best || p < best.p) best = { p, t };
    });
    return best.t;
  }

  function svg(textIn) {
    const m = matrix(textIn), n = m.length;
    const d = m.map((row, y) => row.map((v, x) => (v ? `M${x} ${y}h1v1h-1z` : '')).join('')).join('');
    return `<svg viewBox="0 0 ${n} ${n}" shape-rendering="crispEdges" aria-hidden="true"><path d="${d}" fill="#000"/></svg>`;
  }
  const api = { matrix, svg };
  if (typeof module !== 'undefined') module.exports = api; else window.LCQr = api;
})();

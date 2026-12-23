#!/usr/bin/env node
// Headless acceptance checks for the media browser, content tabs and desktop
// import (T257 to T259, simulator only).
//
// Usage: cargo build && node scripts/media_acceptance.js [screenshot dir]
// Starts the engine on spare ports (never --allow-usb).
// Env: LC_MED_PORT (28835), LC_MED_OSC_PORT (29835), LC_BIN (engine to run),
// LC_BROWSER (chromium, or webkit for the engine family of the Mac app).

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const playwright = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = require('path').join(require('os').tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_MED_PORT || 28835);
const OSC_PORT = Number(process.env.LC_MED_OSC_PORT || 29835);
const BASE = `http://127.0.0.1:${PORT}`;
const BIN = process.env.LC_BIN || path.join(__dirname, '..', 'target', 'debug', 'lasercube-control');
const BROWSER = process.env.LC_BROWSER || 'chromium';
const SHOTS = process.argv[2] || '';
const sleep = ms => new Promise(r => setTimeout(r, ms));

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}
const svg = (shape, colour = '#00ff66') => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><g fill="none" stroke="${colour}">${shape}</g></svg>`;
const star = n => svg(`<polygon points="${Array.from({ length: 10 }, (_, i) => {
  const r = i % 2 ? 18 : 44, a = Math.PI * i / 5 + n * 0.12;
  return `${(50 + r * Math.sin(a)).toFixed(1)},${(50 - r * Math.cos(a)).toFixed(1)}`;
}).join(' ')}"/>`, '#ffb000');

(async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-media-'));
  const mediaDir = path.join(tmp, 'library'), folder = path.join(tmp, 'Show art');
  const put = (rel, data) => {
    fs.mkdirSync(path.dirname(path.join(folder, rel)), { recursive: true });
    fs.writeFileSync(path.join(folder, rel), data);
  };
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
    browser = await playwright[BROWSER].launch();
    const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1 })).newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('dialog', d => { errors.push(`dialog: ${d.message()}`); d.dismiss(); });
    const api = (method, url, body) => page.evaluate(async ([m, u, b]) => {
      const res = await fetch(u, m === 'GET' ? {} : { method: m, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(b || {}) });
      return { status: res.status, json: await res.json().catch(() => null) };
    }, [method, url, body]);
    const state = async () => (await api('GET', '/api/state')).json;
    const pad = async id => (await state()).cues.find(c => c.id === id);
    const library = async () => (await api('GET', '/api/media')).json.items;
    const names = () => page.$$eval('.media-row .media-name', a => a.map(e => e.textContent));
    const said = re => page.waitForFunction(s => new RegExp(s).test(document.getElementById('mediaNote').textContent), re, { timeout: 15000 })
      .then(() => true, () => false);
    const noteText = () => page.textContent('#mediaNote');
    const tab = n => page.click(`.media-tab:text-is("${n}")`);
    const chip = n => page.click(`.media-chip:text-is("${n}")`);
    const shot = async name => { if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `${name}.png`) }); };
    // Pictures drawn by the page itself, so the repository carries no images.
    const picture = (draw, type = 'image/png') => page.evaluate(async ([src, t]) => {
      const cv = document.createElement('canvas');
      cv.width = 640; cv.height = 480;
      new Function('c', src)(cv.getContext('2d'));
      return cv.toDataURL(t).split(',')[1];
    }, [draw, type]).then(b => Buffer.from(b, 'base64'));

    await page.goto(BASE);
    // The Mac web view drops a click when the button's label is written again
    // between press and release, even with the same words.
    await page.evaluate(() => {
      window.rewritten = {};
      new MutationObserver(list => {
        for (const m of list) {
          const b = m.target.closest && m.target.closest('button');
          const words = nodes => [...nodes].map(n => n.textContent).join('');
          if (!b || !m.removedNodes.length || words(m.removedNodes) !== words(m.addedNodes)) continue;
          const key = b.id || b.textContent;
          window.rewritten[key] = (window.rewritten[key] || 0) + 1;
        }
      }).observe(document.body, { subtree: true, childList: true });
    });
    await page.click('#tabClips');
    await page.waitForSelector('.media-row');

    // ---------- Tabs ----------
    check('Scanner is the first tab and holds the built-in patterns', (await names()).join() ===
      'Test Grid,RGB Circle,Horizon Fan,Tunnel,Liquid Sheet,Polygon,RGB Bars,LASER Text,ILDA Test', (await names()).join());
    await page.setInputFiles('#clipFiles', [{ name: 'Ring.svg', mimeType: 'image/svg+xml', buffer: Buffer.from(svg('<circle cx="50" cy="50" r="40"/>')) }]);
    check('An SVG imports as scanner content', await said('1 imported') && (await names())[0] === 'Ring.svg', (await names())[0]);
    const logo = await picture('c.fillStyle="#000";c.fillRect(0,0,640,480);c.fillStyle="#f0f";c.fillRect(120,90,220,300);c.fillStyle="#0ff";c.beginPath();c.arc(460,240,110,0,7);c.fill();');
    await page.setInputFiles('#clipFiles', [{ name: 'Poster.png', mimeType: 'image/png', buffer: logo }]);
    check('A PNG imports from the same button', await said('1 imported'), await noteText());
    check('It opens the Images & video tab and is alone there', (await page.getAttribute('.media-tab:text-is("Images & video")', 'aria-selected')) === 'true' && (await names()).join() === 'Poster', (await names()).join());
    const poster = (await library()).find(i => i.name === 'Poster');
    check('The image is a one-frame clip', poster && poster.kind === 'Video' && poster.frames === 1 && poster.max_points > 20, JSON.stringify(poster));
    const pts = (await api('GET', `/api/media/preview?id=${poster.id}&frame=0&count=1&max=1000`)).json.frames[0].filter(p => p.lit);
    const xs = pts.map(p => p.x), ys = pts.map(p => p.y);
    // 640 x 480 fits a 240 px wide box on the 320 x 180 canvas, and
    // a traced clip fills two thirds of the field, as movies do.
    check('The traced lines sit where the shapes are', Math.abs(Math.min(...xs) + 0.313) < 0.04 && Math.abs(Math.max(...xs) - 0.39) < 0.04 && Math.abs(Math.max(...ys) - 0.235) < 0.04,
      [Math.min(...xs), Math.max(...xs), Math.max(...ys)].map(v => v.toFixed(3)).join());
    check('An image shows no rate or playback', await page.isHidden('#mediaTiming'));
    const dark = await picture('c.lineWidth=30;c.strokeStyle="#000";c.strokeRect(150,100,340,280);');
    await page.setInputFiles('#clipFiles', [{ name: 'Black on clear.png', mimeType: 'image/png', buffer: dark }]);
    check('Black art on a clear background is found', await said('1 imported'), await noteText());
    const blank = await picture('c.fillStyle="#000";c.fillRect(0,0,640,480);');
    await page.setInputFiles('#clipFiles', [{ name: 'Night.png', mimeType: 'image/png', buffer: blank }]);
    check('An empty image is refused in plain words', await said('Night.png: no lines found in this image'), await noteText());
    await page.setInputFiles('#clipFiles', [{ name: 'Broken.jpg', mimeType: 'image/jpeg', buffer: Buffer.from('nope') }]);
    check('A broken image is refused in plain words', await said("Broken.jpg can't be read here"), await noteText());
    await chip('Video');
    check('No match says so', await page.isVisible('#mediaEmpty') && /Nothing matches/.test(await page.textContent('#mediaEmpty')));
    await tab('Scanner');
    check('Images stay out of the Scanner tab', (await names()).length === 10 && !(await names()).includes('Poster'));
    await page.focus('.media-tab[aria-selected="true"]');
    await page.keyboard.press('ArrowRight');
    check('Arrow keys move between the tabs', (await names()).includes('Poster'));
    await tab('Scanner');

    // A slow library read that began before an import must not hide the import.
    let held = 0;
    await page.route('**/api/media', async r => {
      if (r.request().method() !== 'GET' || held++) return r.continue();
      const old = await r.fetch();
      await sleep(1500);
      await r.fulfill({ response: old });
    });
    await tab('Images & video');
    await page.click('#tabShow');
    await page.click('#tabClips');
    await page.waitForTimeout(150);
    await page.setInputFiles('#clipFiles', [{ name: 'Late.svg', mimeType: 'image/svg+xml', buffer: Buffer.from(svg('<path d="M10 10 L90 50 L10 90 Z"/>')) }]);
    await said('1 imported');
    check('An import shows even while an older library read is slow', held > 0 && (await names()).includes('Late.svg'), `${held} reads, ${(await names()).join()}`);
    await page.unroute('**/api/media');
    await tab('Scanner');

    // ---------- Built-in patterns on pads ----------
    await chip('Built-in');
    const before = await state();
    await page.click('.media-row:has-text("Tunnel")');
    check('A pattern shows no file actions', await page.isHidden('#btnMediaDelete') && await page.isHidden('#btnClipPlay') && await page.isHidden('#mediaTiming'));
    await api('POST', '/api/cue', { id: 1 });
    await page.click('#btnMediaAssign');
    await page.click('#cue-1');
    await page.waitForFunction(() => /Next fire: Tunnel/.test(document.getElementById('cue-1').textContent), null, { timeout: 4000 }).catch(() => {});
    let s = await state();
    check('A pattern put on the playing pad waits for the next fire', s.pattern === 'test_grid' && s.cues[0].pattern === 'tunnel' && /Next fire: Tunnel/.test(await page.textContent('#cue-1')), await page.textContent('#cue-1'));
    check('Nothing armed or lit', s.output_state === before.output_state && s.output_state === 'disarmed');
    await page.click('#cue-1');
    check('The pad plays it when fired', (await state()).pattern === 'tunnel');
    check('Both kinds at once are refused', (await api('POST', '/api/cue_media', { cue: 2, media: poster.id, pattern: 'tunnel' })).status === 400);
    check('A pattern cannot replace the Clip Player', (await api('POST', '/api/cue_media', { cue: 10, pattern: 'tunnel' })).status === 400);
    await page.click('#tabClips');
    await tab('Scanner');
    await page.click('.media-row:has-text("Horizon Fan")');
    await page.click('#btnMediaAssign');
    await page.click('#cueGrid > :nth-child(10)');
    check('A refused pad says why', await said('Clip Player'), await noteText());

    await page.click('#btnMediaAdd');
    await shot('add-menu-dark');
    const chooser = page.waitForEvent('filechooser', { timeout: 5000 });
    await page.click('#btnMediaFolder');
    check('Add, Import folder opens the system file dialog', await chooser.then(c => c.isMultiple(), () => false));
    check('The Add menu closes after a choice', await page.isHidden('#mediaAdd'));

    // ---------- Folders ----------
    for (let n = 1; n <= 6; n++) put(`Star/star_${n}.svg`, star(n));
    for (let n = 1; n <= 3; n++) put(`Other/star_${n}.svg`, star(n * 3));
    put('Square.svg', svg('<rect x="15" y="15" width="70" height="70"/>', '#ff00ff'));
    put('Deep/er/Card.png', await picture('c.fillStyle="#000";c.fillRect(0,0,640,480);c.fillStyle="#0f0";c.fillRect(200,60,240,360);'));
    put('Notes.txt', 'set list');
    put('.DS_Store', 'x');
    const count = (await library()).length;
    if (BROWSER === 'chromium') {
      await page.setInputFiles('#clipFolder', folder);
      check('A folder from the file dialog imports', await said('4 imported · 1 other file left out'), await noteText());
      const got = (await library()).slice(count);
      check('Numbered files in one folder are one sequence, folders kept apart', got.filter(i => i.kind === 'SvgSeq').map(i => i.frames).sort().join() === '3,6', got.map(i => `${i.name}:${i.frames}`).join());
      // A real folder drag from the desktop, through the browser's own path.
      const more = path.join(tmp, 'Dropped');
      fs.mkdirSync(path.join(more, 'in'), { recursive: true });
      fs.writeFileSync(path.join(more, 'in', 'Hex.svg'), svg('<polygon points="50,8 86,29 86,71 50,92 14,71 14,29"/>', '#00ffff'));
      const cdp = await page.context().newCDPSession(page);
      const data = { items: [], files: [more], dragOperationsMask: 1 };
      for (const type of ['dragEnter', 'dragOver']) await cdp.send('Input.dispatchDragEvent', { type, x: 400, y: 400, data });
      check('A file held over the console shows the drop sign', await page.evaluate(() => document.body.classList.contains('dropping')));
      await cdp.send('Input.dispatchDragEvent', { type: 'drop', x: 400, y: 400, data });
      await page.waitForFunction(() => [...document.querySelectorAll('.media-name')].some(e => e.textContent === 'Hex.svg'), null, { timeout: 8000 }).catch(() => {});
      check('A dropped folder imports what is inside it', (await library()).some(i => i.name === 'Hex.svg'), await noteText());
      const empty = path.join(tmp, 'Papers');
      fs.mkdirSync(empty);
      fs.writeFileSync(path.join(empty, 'a.txt'), 'x');
      await page.setInputFiles('#clipFolder', empty);
      check('A folder with nothing usable says so', await said('No laser files, images or movies'), await noteText());
    } else {
      // This browser takes no folder from a script; the files go in directly.
      const at = p => path.join(folder, p);
      await page.setInputFiles('#clipFiles', [...[1, 2, 3, 4, 5, 6].map(n => at(`Star/star_${n}.svg`)), at('Square.svg'), at('Deep/er/Card.png')]);
      check('Mixed files import together', await said('3 imported'), await noteText());
    }

    // ---------- Browser ----------
    await page.click('#tabClips');
    await tab('Scanner');
    const settle = async () => { await page.waitForTimeout(500); };
    await page.click('#btnMediaBrowse');
    await settle();
    const box = await page.evaluate(() => {
      const r = q => { const b = document.querySelector(q).getBoundingClientRect(); return [b.left, b.top, b.right, b.bottom].map(Math.round); };
      const d = document.documentElement;
      return { browser: r('#mediaBrowser'), bar: r('header.status'), rack: r('.rack'), tile: r('.media-row'), page: d.scrollHeight <= innerHeight + 1 && d.scrollWidth <= innerWidth + 1,
        blackout: document.elementFromPoint(...(() => { const b = document.getElementById('btnBlackout').getBoundingClientRect(); return [b.left + b.width / 2, b.top + b.height / 2]; })())?.closest('button')?.id };
    });
    check('The browser opens beside the panel and under the safety bar', box.browser[1] >= box.bar[3] - 1 && box.browser[2] <= box.rack[0] + 8 && box.browser[2] - box.browser[0] > 700, JSON.stringify(box));
    check('Blackout stays in reach and the page does not scroll', box.blackout === 'btnBlackout' && box.page, box.blackout);
    check('Tiles are large', box.tile[2] - box.tile[0] >= 160, box.tile.join());
    const ink = () => page.evaluate(() => {
      const cv = document.querySelector('.media-row:hover canvas'), d = cv.getContext('2d').getImageData(0, 0, cv.width, cv.height).data;
      let h = 0;
      for (let i = 0; i < d.length; i += 4) h = (h * 31 + d[i] + d[i + 1] * 3 + d[i + 2] * 7) | 0;
      return h;
    });
    await page.hover('.media-row:has-text("Horizon Fan")');
    await page.waitForTimeout(700);
    const a = await ink();
    await page.waitForTimeout(300);
    check('The tile under the pointer moves', a !== await ink());
    await page.selectOption('#mediaSort', 'name', { force: true });
    const own = (await names()).filter(n => !/Grid|Circle|Fan|Tunnel|Sheet|Polygon|Bars|LASER|ILDA/.test(n));
    check('Sort by name keeps built-ins last', own.join() === [...own].sort((x, y) => x.localeCompare(y, undefined, { numeric: true })).join() && (await names()).indexOf('Horizon Fan') === own.length, (await names()).join());
    await page.selectOption('#mediaSort', 'new', { force: true });
    check('Newest first', (await names())[0] === (await library()).filter(i => i.kind !== 'Video').pop().name, (await names()).join());
    await page.selectOption('#mediaSort', 'added', { force: true });
    await page.click('.media-row:has-text("Ring")');
    await page.focus('#mediaList');
    await page.keyboard.press('ArrowRight');
    const sel = () => page.$eval('.media-row[aria-selected="true"] .media-name', e => e.textContent);
    check('Arrow keys walk the tiles', (await sel()) === (await names())[1], await sel());
    await shot('browser-scanner-dark');

    const drag = async (name, cue) => {
      await page.hover(`.media-row:has-text("${name}")`);
      await page.mouse.down();
      const from = await page.locator(`.media-row:has-text("${name}")`).boundingBox();
      await page.mouse.move(from.x + 60, from.y + 60, { steps: 4 });
      await page.waitForSelector('#cueGrid', { state: 'visible', timeout: 3000 });
      const to = await page.locator(cue).boundingBox();
      await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 6 });
      if (name === 'Ring') await shot('browser-drag-dark');
      await page.mouse.up();
      await page.waitForTimeout(400);
    };
    const onAir = (await state()).pattern;
    await drag('Ring', '#cueGrid > :nth-child(3)');
    check('A tile dragged to a pad is on it', (await pad(3)).media?.name === 'Ring.svg', JSON.stringify(await pad(3)));
    check('The browser stays open for the next one', await page.isVisible('#mediaBrowser') && await page.isHidden('#assignBar'));
    await drag('Polygon', '#cueGrid > :nth-child(12)');
    check('A pattern dragged to an empty pad makes a new pad', (await pad(12))?.pattern === 'polygon', JSON.stringify(await pad(12)));
    await drag('Ring', 'header.status');
    check('A drag dropped elsewhere assigns nothing', await page.isHidden('#assignBar') && (await state()).cues.filter(c => c.media?.name === 'Ring.svg').length === 1);
    check('Dragging never changed what is on air', (await state()).pattern === onAir);
    // ---------- Take a clip off a pad (T248) ----------
    await page.click('.media-row:has-text("Ring")');
    await api('POST', '/api/cue', { id: 3 });
    await api('POST', '/api/arm_step'); await api('POST', '/api/laser_on');
    await page.waitForFunction(() => state.active_cue === 3 && state.output_state === 'laser_on', null, { timeout: 4000 });
    await page.click('#mediaPads button:text-is("Take off pad 3")');
    await page.waitForFunction(() => document.getElementById('mediaPads').hidden, null, { timeout: 4000 }).catch(() => {});
    s = await state();
    check('Taking a clip off the playing pad leaves it on air', s.media.playing?.name === 'Ring.svg' && s.output_state === 'laser_on', JSON.stringify(s.media.playing));
    check('The pad is blank and says what comes next', (await pad(3)).pattern === 'blank' && !(await pad(3)).media && s.media.pending?.next === 'blank' && /Next fire: blank/.test(await page.textContent('#cue-3')), await page.textContent('#cue-3'));
    check('Nothing is left to take off', await page.isHidden('#mediaPads'));
    await api('POST', '/api/cue', { id: 3 });
    // The preview follows the engine by a frame or two.
    await page.waitForFunction(() => state.pattern === 'blank' && !state.preview.some(p => p.lit), null, { timeout: 2000 }).catch(() => {});
    s = await state();
    check('The next fire is blank', s.pattern === 'blank' && !s.media.playing && !s.preview.some(p => p.lit), s.pattern);
    await api('POST', '/api/disarm');
    await api('POST', '/api/cue', { id: 1 });
    await page.click('.media-row:has-text("Tunnel")');
    check('A built-in pattern has nothing to take off', await page.isHidden('#mediaPads'));

    await tab('Images & video');
    await settle();
    await page.click('.media-row:has-text("Poster")');
    check('Selecting a tile shows its details in the panel', await page.isVisible('#mediaSelected') && /Poster/.test(await page.textContent('#clipInfo')));
    await settle();
    await shot('browser-pictures-dark');
    await page.evaluate(() => { document.documentElement.dataset.avTheme = 'light'; if (typeof applyTheme === 'function') applyTheme('light'); });
    await tab('Scanner');
    await page.click('.media-row:has-text("Ring")');
    await settle();
    await shot('browser-scanner-light');
    await page.evaluate(() => applyTheme('dark'));

    // Safety keys and the live picture, with the simulated laser on.
    await api('POST', '/api/arm_step'); await api('POST', '/api/laser_on');
    await page.waitForFunction(() => !document.getElementById('mbLive').hidden, null, { timeout: 4000 }).catch(() => {});
    check('The live picture shows over the browser while the laser is on', (await state()).output_state === 'laser_on' && await page.isVisible('#mbLive'), (await state()).output_state);
    await shot('browser-live-dark');
    // Blackout has to work in the middle of a drag too.
    const ring = await page.locator('.media-row:has-text("Ring")').boundingBox();
    await page.mouse.move(ring.x + 40, ring.y + 40);
    await page.mouse.down();
    await page.mouse.move(ring.x + 90, ring.y + 90, { steps: 4 });
    await page.keyboard.press('Escape');
    await page.waitForTimeout(300);
    check('Esc blacks out in the middle of a drag', await page.isVisible('.media-ghost') && (await state()).output_state !== 'laser_on', (await state()).output_state);
    await page.mouse.up();
    check('Letting go away from the pads leaves nothing behind', await page.locator('.media-ghost').count() === 0 && await page.isHidden('#assignBar'));
    await api('POST', '/api/laser_on');
    await page.waitForFunction(() => state.output_state === 'laser_on', null, { timeout: 4000 });
    await page.focus('#mediaList');
    await page.keyboard.press('Space');
    await page.waitForTimeout(300);
    check('Space is still Blackout in the browser', (await state()).output_state !== 'laser_on' && await page.isVisible('#mediaBrowser'), (await state()).output_state);
    await page.waitForFunction(() => document.getElementById('mbLive').hidden, null, { timeout: 3000 }).catch(() => {});
    check('The live picture goes away after Blackout', await page.isHidden('#mbLive'));
    await api('POST', '/api/disarm');

    await page.setViewportSize({ width: 1920, height: 1080 });
    await settle();
    await shot('browser-1920-dark');
    await page.setViewportSize({ width: 800, height: 1000 });
    await settle();
    check('A narrow window goes back to the panel list', await page.isHidden('#mediaBrowser') && await page.evaluate(() => !!document.querySelector('#panelClips #mediaFind')));
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.click('#tabClips');
    await settle();
    await shot('panel-dark');
    await page.click('#btnMediaBrowse');
    await page.click('#mbClose');
    check('Close puts the list back in the panel', await page.isHidden('#mediaBrowser') && await page.isVisible('#panelClips #mediaList'));
    const rewritten = await page.evaluate(() => Object.keys(window.rewritten).filter(k => window.rewritten[k] > 50));
    check('No button label is written again on every update', rewritten.length === 0, rewritten.join());
    check('No page errors', errors.length === 0, errors.join(' | '));
  } catch (e) {
    check('Run finished', false, e.stack);
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
  console.log(`\n${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

#!/usr/bin/env node
// Follows the media library and SVG motion steps of docs/OPERATOR.md in the
// console, word for word (T208, simulator only). Every control is found by the
// bold label the manual prints, so a renamed button or a stale step fails here.
//
// Usage: cargo build && node scripts/operator_docs_check.js
// Env: LC_DOCS_PORT (28895), LC_DOCS_OSC_PORT (29895), LC_BIN.

const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { chromium } = require('playwright');
// Input settings saved on this computer must not change the run.
process.env.LASERCUBE_INPUTS_FILE = path.join(os.tmpdir(), `lc-inputs-${process.pid}.json`);

const PORT = Number(process.env.LC_DOCS_PORT || 28895);
const OSC_PORT = Number(process.env.LC_DOCS_OSC_PORT || 29895);
const BASE = `http://127.0.0.1:${PORT}`;
const ROOT = path.join(__dirname, '..');
const BIN = process.env.LC_BIN || path.join(ROOT, 'target', 'debug', 'lasercube-control');
const DOC = fs.readFileSync(path.join(ROOT, 'docs', 'OPERATOR.md'), 'utf8');
const sleep = ms => new Promise(r => setTimeout(r, ms));

let failed = 0, passed = 0;
function check(name, ok, detail = '') {
  ok ? passed++ : failed++;
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail !== '' ? '  (' + detail + ')' : ''}`);
}
const section = title => {
  const at = DOC.indexOf(`### ${title}`);
  if (at < 0) throw new Error(`OPERATOR.md has no section "${title}"`);
  return DOC.slice(at + 4, DOC.indexOf('\n#', at + 4));
};
const LIBRARY = section('Media library (Clips tab)');
const MOTION = section('SVG motion (drawings that move)');
const SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200"><g fill="none">
<rect id="box" x="30" y="30" width="60" height="60" stroke="#ff0000"/>
<circle id="ring" cx="140" cy="140" r="30" stroke="#00ff00"/></g></svg>`;
const file = name => ({ name, mimeType: 'image/svg+xml', buffer: Buffer.from(SVG) });

(async () => {
  const mediaDir = fs.mkdtempSync(path.join(os.tmpdir(), 'lc-docs-'));
  const server = spawn(BIN, ['serve', '--port', String(PORT), '--osc-port', String(OSC_PORT), '--media-dir', mediaDir], { stdio: 'ignore', env: { ...process.env, RUST_LOG: 'warn' } });
  let browser;
  try {
    for (let i = 0; i < 100; i++) { try { await fetch(`${BASE}/api/state`); break; } catch { await sleep(100); } }
    browser = await chromium.launch();
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(6000);
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('dialog', d => { errors.push(`dialog: ${d.message()}`); d.dismiss(); });
    const state = async () => (await fetch(`${BASE}/api/state`)).json();
    const items = async () => (await (await fetch(`${BASE}/api/media`)).json()).items;
    const until = async (pred, ms = 4000) => {
      const end = Date.now() + ms;
      let s;
      do { s = await state(); if (pred(s)) return s; await sleep(50); } while (Date.now() < end);
      return s;
    };
    const lit = s => s.preview.filter(p => p.lit).length;
    const esc = s => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    /// The visible control with this label, which the section has to print in bold.
    const control = (doc, label, within = 'body') => {
      if (!doc.includes(`**${label}**`)) throw new Error(`the manual does not name **${label}** here`);
      const bare = esc(label.replace(/…$/, ''));
      return page.locator(within).locator('button:visible, [role="tab"]:visible', { hasText: new RegExp(`^\\s*${bare}(…|\\s|$)`) }).first();
    };
    const press = async (doc, label, within) => {
      const found = await control(doc, label, within).click().then(() => true, e => e.message.split('\n')[0]);
      check(`press ${label}`, found === true, found === true ? '' : found);
    };
    const choose = async (doc, label, name) => {
      const [chooser] = await Promise.all([page.waitForEvent('filechooser'), press(doc, label)]);
      await chooser.setFiles(file(name));
    };
    const pad = n => page.locator('#cueGrid > *').nth(n - 1);
    const holds = (n, name) => s => s.cues.some(c => c.id === n && c.media && c.media.name.startsWith(name));

    await page.goto(BASE);
    await page.waitForFunction(() => window.LCMotion && window.LCMedia);
    const start = await state();

    // ---------- Media library ----------
    await page.click('#tabClips');
    await page.waitForSelector('.media-row');
    for (const t of ['Images & video', 'Scanner']) await press(LIBRARY, t);
    await press(LIBRARY, 'Add');
    const choices = (await page.locator('#mediaAdd > button:visible').allTextContents()).map(t => t.trim().replace(/…$/, ''));
    check('the manual names every choice under Add', choices.length === 5 && choices.every(c => LIBRARY.includes(`**${c}**`)), choices.join(', '));
    await choose(LIBRARY, 'Import files', 'Logo.svg');
    await page.waitForSelector('.media-row:has-text("Logo.svg")');
    let s = await state();
    check('importing changes no pad and no output', JSON.stringify(s.cues) === JSON.stringify(start.cues) && s.output_state === 'disarmed');
    await page.click('.media-row:has-text("Logo.svg")');
    await press(LIBRARY, 'Assign to pad');
    await pad(3).click();
    check('the pad holds the clip', holds(3, 'Logo')(await until(holds(3, 'Logo'))));
    await page.click('#tabClips');
    await press(LIBRARY, 'Play', '#mediaSelected');
    s = await until(x => x.active_cue === 10);
    check('Play fires pad 10 and leaves the laser off', s.active_cue === 10 && s.output_state === 'disarmed', `pad ${s.active_cue}`);
    await press(LIBRARY, 'Stop', '#mediaSelected');
    s = await until(x => x.pattern === 'blank');
    check('Stop fires the Blank pad', s.pattern === 'blank', s.pattern);
    await page.click('.media-row:has-text("Logo.svg")');
    check('Delete is refused while a pad uses the item', LIBRARY.includes('**Delete** is refused') && await (async () => {
      const b = control(LIBRARY, 'Delete', '#mediaSelected');
      if (!await b.isDisabled()) {
        await b.click();
        if (await page.isVisible('#mediaDeleteYes')) await page.click('#mediaDeleteYes');
      }
      await sleep(400);
      return (await items()).some(i => i.name === 'Logo.svg');
    })());
    const off = page.locator('button:visible', { hasText: 'Take off pad 3' });
    check('Take off pad carries the pad number', LIBRARY.includes('**Take off pad**') && await off.count() === 1);
    await off.click();
    check('the pad is empty again', !(await until(x => !holds(3, 'Logo')(x))).cues.find(c => c.id === 3).media);
    await press(LIBRARY, 'Browse');
    check('Browse opens the library large, with Blackout in reach', await page.isVisible('#mediaBrowser') && await page.isVisible('#btnBlackout'));
    await page.click('#mbClose');

    // ---------- SVG motion ----------
    await press(MOTION, 'Add');
    await choose(MOTION, 'Animate an SVG', 'Badge.svg');
    await page.waitForSelector('#motionEd:not([hidden])');
    const ready = async () => { await sleep(150); await page.waitForFunction(() => !document.getElementById('moSave').disabled); };
    await ready();
    const tracks = () => page.locator('#moTracks .mo-line').count();
    check('a still drawing starts with Draw on', MOTION.includes('**Draw on**') && /Draw on/.test(await page.textContent('#moTracks')));
    check('New track is on screen', MOTION.includes('**New track**') && await page.locator('#motionEd', { hasText: 'New track' }).count() === 1);
    const kinds = await page.$$eval('#moKind option', o => o.map(e => e.textContent.trim()));
    check('the manual names every kind of track', kinds.every(k => MOTION.includes(`**${k}**`)), kinds.join(', '));
    const had = await tracks();
    await page.selectOption('#moKind', { label: 'Fade' }, { force: true });
    await press(MOTION, 'Add track', '#motionEd');
    await ready();
    check('Add track adds one', await tracks() === had + 1, `${had} to ${await tracks()}`);
    await page.locator('#moShapeList label', { hasText: '#ring' }).locator('input').uncheck();
    await ready();
    const keysBefore = await page.locator('#moTracks .mo-key').count();
    const ruler = await page.locator('#moScrub').boundingBox();
    await page.mouse.click(ruler.x + ruler.width * 0.4, ruler.y + 6);
    await press(MOTION, 'Add at playhead', '#motionEd');
    await ready();
    check('Add at playhead adds a key', await page.locator('#moTracks .mo-key').count() === keysBefore + 1);
    await page.evaluate(() => document.activeElement.blur());
    const label = () => page.textContent('#moPlay');
    const was = await label();
    await page.keyboard.press('p');
    check('P plays and pauses', MOTION.includes('**P** plays and pauses') && await label() !== was, `${was} to ${await label()}`);
    const views = await page.$$eval('#moView option', o => o.map(e => e.textContent.trim()));
    check('Preview offers Source and Through output filter', ['Source', 'Through output filter'].every(v => views.includes(v) && MOTION.includes(v)), views.join(', '));
    check('nothing was saved yet', (await items()).every(i => i.kind !== 'Motion'));
    await press(MOTION, 'Put on a pad…', '#motionEd');
    await pad(4).click();
    s = await until(holds(4, 'Badge'));
    check('the pad holds the motion', holds(4, 'Badge')(s) && (await items()).some(i => i.kind === 'Motion'));
    check('the editor changed nothing on the output', s.output_state === 'disarmed' && s.pattern === 'blank', `${s.output_state}, ${s.pattern}`);

    // Section 2: ARM, LASER ON, the pad, then Blackout.
    await pad(4).click();
    await page.click('#btnArm');
    await until(x => x.output_state === 'armed');
    await page.click('#btnLaserOn');
    s = await until(x => x.output_state === 'laser_on' && lit(x) > 20);
    check('the pad plays in the simulator', s.output_state === 'laser_on' && lit(s) > 20, `${lit(s)} lit points`);
    await page.keyboard.press('Escape');
    s = await until(x => x.output_state === 'armed');
    check('Esc is Blackout and stays armed', s.output_state === 'armed', s.output_state);
    await page.click('#btnDisarm');
    check('Disarm ends it', (await until(x => x.output_state === 'disarmed')).output_state === 'disarmed');
    check('no page errors', errors.length === 0, errors.join(' | '));
  } catch (e) {
    check('the run finished', false, e.message.split('\n')[0]);
  } finally {
    if (browser) await browser.close();
    server.kill('SIGINT');
    fs.rmSync(mediaDir, { recursive: true, force: true });
  }
  console.log(`\n${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})();

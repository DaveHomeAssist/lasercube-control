// Only invoked by the isolated Rust integration test.
const assert = require('node:assert/strict');
const {chromium} = require('playwright');
const url = process.argv[2];
assert.match(url, /^http:\/\/127\.0\.0\.1:\d+$/);
const svg = n => ({
  name: 'curve' + n + '.svg', mimeType: 'image/svg+xml',
  buffer: Buffer.from('<svg viewBox="0 0 100 100"><path d="M5 50 C20 ' + n + ' 80 95 95 50" fill="none" stroke="red"/></svg>'),
});
async function check() {
  const state = await (await fetch(url + '/api/state')).json();
  assert.equal(state.allow_usb, false);
  assert.equal(state.mode, 'simulator');
  assert.equal(state.armed, false);
  assert.equal(state.output_state, 'disarmed');
  assert.equal(state.clip, null);
  return state;
}
async function run() {
  const before = await check();
  const browser = await chromium.launch({chromiumSandbox:true, executablePath:process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH});
  try {
    const page = await browser.newPage({viewport:{width:1280,height:800}});
    page.setDefaultTimeout(6000);
    const errors = [];
    page.on('pageerror', e => { errors.push(e.message); console.error(e.message); });
    await page.route('**/*', route => {
      const r = route.request(), u = new URL(r.url());
      if (u.origin === url && (r.method() === 'GET' ||
          ['/api/heartbeat','/api/blackout','/api/clip','/api/media/preview','/api/blind'].includes(u.pathname))) return route.continue();
      errors.push(u.pathname);
      return route.abort();
    });
    await page.goto(url);
    await page.click('#tabClips');
    await page.click('#mediaPicker summary');
    const files = page.locator('#mediaFiles');
    const wait = (id, s) => page.waitForFunction(([id,s]) => document.getElementById(id).textContent.includes(s), [id,s]);
    await files.setInputFiles([svg(10), svg(2), {...svg(30),name:'single.svg'}]);
    await wait('mediaCount','2 of 2');
    await files.setInputFiles([svg(2),svg(10)]);
    await wait('mediaCount','2 of 2');
    await page.waitForFunction(() => !document.querySelector('#mediaImport').disabled);
    assert.equal(await page.locator('#mediaList button').count(), 2);
    await page.fill('#mediaSearch','curve10');
    await wait('mediaCount','1 of 2');
    await wait('mediaName','curve2.svg');
    await page.fill('#mediaSearch','');
    await page.click('#mediaKinds button:text-is("ILD")');
    await wait('mediaList','No matching');
    await page.click('#mediaKinds button:text-is("SVG")');
    await page.click('#mediaList button:has-text("single.svg")');
    const drawn = () => page.waitForFunction(() => {
      const c = document.getElementById('mediaCanvas');
      return c.getContext('2d').getImageData(0,0,c.width,c.height).data.filter((v,i)=>i%4===3 && v>0).length > 100;
    });
    await drawn();
    await page.click('#mediaDraw');
    await wait('mediaFrame','/ 50');
    await drawn();
    await page.click('#mediaPause');
    assert.equal(await page.locator('#mediaPause').innerText(),'Resume');
    for (const key of ['Space','Escape']) {
      const blackout = page.waitForResponse(url + '/api/blackout');
      await page.focus('#mediaSearch');
      await page.keyboard.press(key);
      assert.ok((await blackout).ok());
    }
    const after = await check();
    assert.equal(after.pattern,before.pattern);
    assert.equal(after.blind,null);
    console.log('Picker grouping, duplicate, search, filters, visible curve, draw-on, pause, Space/Escape passed.');
    await page.click('#mediaPicker summary');
    await page.click('#btnBlind');
    await page.waitForSelector('body[data-blind="on"]');
    await page.selectOption('#clipPlayback','once');
    await page.setInputFiles('#clipFiles',Array.from({length:32},(_,i)=>svg(i)));
    await wait('clipInfo','32 fr');
    await page.click('#btnClipPlay');
    await page.waitForFunction(() => state.blind.clip_frame > 0 && !state.blind.clip_done &&
      document.getElementById('clipInfo').textContent.includes('▶ ' + (state.blind.clip_frame + 1) + '/32'));
    assert.ok((await check()).blind_preview.some(p=>p.lit));
    await wait('clipInfo','done, blank');
    const done = await check();
    assert.ok(done.blind.clip_done && !done.blind_preview.some(p=>p.lit));
    await page.click('#btnClipPlay');
    await wait('clipInfo','▶');
    await page.selectOption('#clipPlayback','loop');
    await page.waitForFunction(() => state.blind.clip_frame > 20);
    await page.waitForFunction(() => state.blind.clip_frame < 10 && !state.blind.clip_done);
    assert.ok((await check()).blind_preview.some(p=>p.lit));
    assert.deepEqual(errors,[]);
    console.log('Blind curved sequence, visible frame counter, Once blank, replay, Loop wrap and disarmed state passed.');
  } finally { await browser.close(); }
}
run().catch(e=>{console.error(e);process.exitCode=1;});

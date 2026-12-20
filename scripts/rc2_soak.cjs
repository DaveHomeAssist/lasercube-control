// Dedicated local simulator only. No URL, engine override, or USB options.
const assert = require('node:assert/strict');
const {spawn} = require('node:child_process');
const {chromium} = require('playwright');
const {setTimeout:delay} = require('node:timers/promises');
const net = require('node:net');
async function run(){
  const socket = net.createServer();
  await new Promise(resolve=>socket.listen(0,'127.0.0.1',resolve));
  const port=socket.address().port;
  await new Promise(resolve=>socket.close(resolve));
  const base='http://127.0.0.1:'+port;
  const browser=await chromium.launch();
  const child=spawn('./target/debug/lasercube-control',['serve','--port',String(port),'--osc-port','0'],{stdio:'ignore'});
  try {
    await delay(1000);
    const state=async()=>{
      assert.equal(child.exitCode,null);
      const s=await (await fetch(base+'/api/state')).json();
      assert.equal(s.mode,'simulator'); assert.equal(s.allow_usb,false);
      return s;
    };
    assert.equal((await state()).output_state,'disarmed');
    for (const [w,h,d] of [[1366,768,1],[1920,1080,1],[1920,1080,1.25],[2560,1440,1.25],[3840,2160,1.5]]) {
      const page=await browser.newPage({viewport:{width:w/d,height:h/d},deviceScaleFactor:d});
      await page.goto(base);
      await page.click('#btnDiag');
      await page.click('#reportForm summary');
      await page.fill('#reportNote','Layout check');
      await page.click('#reportReview');
      await page.locator('#reportSave').scrollIntoViewIfNeeded();
      for (const id of ['#btnBlackout','#reportSave']) {
        const b=await page.locator(id).boundingBox();
        assert.ok(b && b.x>=0 && b.y>=0 && b.x+b.width<=w/d+1 && b.y+b.height<=h/d+1, id);
      }
      console.log('PASS viewport',w,h,d);
      await page.close();
    }
    const page=await browser.newPage({viewport:{width:1440,height:900}});
    await page.goto(base);
    const post=async(path,data={})=>{
      await state();
      await page.evaluate(async ([path,data])=>{
        const r=await fetch('/api/'+path,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(data)});
        if(!r.ok)throw Error(path+' '+r.status);
      },[path,data]);
    };
    await post('cue',{id:1});
    await post('arm_step'); await post('laser_on');
    const started=Date.now();
    let cycle=0;
    while(Date.now()-started<3600000){
      assert.equal((await state()).output_state,'laser_on');
      await page.click('#btnBlind');
      await page.waitForSelector('body[data-blind="on"]');
      if(cycle%3===0) {
        const files=Array.from({length:24},(_,i)=>({name:'orbit'+i+'.svg',data:Buffer.from('<svg viewBox="0 0 100 100"><path d="M5 50 C20 '+i+' 80 95 95 50" fill="none" stroke="red"/></svg>').toString('base64')}));
        await post('clip',{action:'load',files,fps:12,playback:'loop',framing:'content'});
        await post('clip',{action:'play'});
      } else await page.click(cycle%3===1?'#cue-4':'#cue-1');
      await page.click('#btnBlindApply:enabled');
      await page.waitForSelector('body[data-blind="off"]');
      if(cycle%3===0){
        await delay(350);
        const live=await state();
        assert.equal(live.pattern,'clip');assert.ok(live.clip_frame>0);
      }
      if(cycle%5===0){await page.click('#btnDiag');await page.click('#btnDiagClose');}
      console.log('PASS cycle',++cycle,new Date().toISOString());
      for(let n=0;n<6;n++){await delay(5000);assert.equal((await state()).output_state,'laser_on');}
    }
    await post('blackout'); assert.equal((await state()).output_state,'disarmed');
    console.log('PASS 60-minute mixed simulator session',cycle);
  } finally {child.kill('SIGINT');await browser.close();}
}
run().catch(e=>{console.error(e);process.exitCode=1;});

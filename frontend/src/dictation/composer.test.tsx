import {afterAll,beforeAll,expect,test} from 'bun:test';
import {chromium,type Browser,type Page} from 'playwright';

let browser:Browser;
let server:ReturnType<typeof Bun.serve>;
beforeAll(async()=>{
 const fixture=await Bun.build({
  entrypoints:['./mic.tsx'],target:'browser',
  files:{'./mic.tsx':`
   import React,{useState,useMemo} from 'react';
   import {createRoot} from 'react-dom/client';
   import {DictationSettings} from './frontend/src/dictation/settings';
   import {DictationControl} from './frontend/src/dictation/composer';
   import {startCapture} from './frontend/src/dictation/capture';
   Object.assign(window,{startCapture});
   function Fixture(){
    const [draft,setDraft]=useState('left right');
    const [key,navigate]=useState(0);
    const [disabled,setDisabled]=useState(false);
    const [session,setSession]=useState('one');
    const drafts=useMemo(()=>({get:()=>document.querySelector('textarea').value,set:(_,text)=>setDraft(text)}),[key]);
    return <><textarea id="prompt" value={draft} onChange={e=>setDraft(e.target.value)}/>
     <button onClick={()=>navigate(key+1)}>Navigate</button>
     <button onClick={()=>setDisabled(!disabled)}>Toggle sending</button>
     <button onClick={()=>setSession('two')}>Switch session</button>
     <DictationControl sessionId={session} navigationKey={key} drafts={drafts} disabled={disabled} onSettings={()=>{}}/>
    </>;
   }
   createRoot(document.getElementById('root')).render(location.pathname==='/settings'?<DictationSettings/>:<Fixture/>);
  `},
 });
 const script=await fixture.outputs[0].text();
 server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(request){
  if(request.url.endsWith('/mic.js'))return new Response(script,{headers:{'Content-Type':'text/javascript'}});
  if(request.url.endsWith('/api/dictation'))return Response.json({available:true,enabled:true,models:[],state:'unverified'});
  return new Response('<div id="root"></div><script type="module" src="/mic.js"></script>',{headers:{'Content-Type':'text/html'}});
 }});
 browser=await chromium.launch({executablePath:process.env.DECK2_CHROMIUM});
});
afterAll(async()=>{await browser?.close();await server?.stop(true);});

const spoken='¡Una vez más! ¡Una vez más! The end.';
async function openFixture(page:Page){
 page.setDefaultTimeout(2000);
 await page.addInitScript(()=>{
  Object.defineProperty(navigator.mediaDevices,'getUserMedia',{value:async()=>({getTracks:()=>[],getAudioTracks:()=>[]})});
  Object.assign(window,{
   AudioContext:class{
    sampleRate=16000;
    audioWorklet={addModule:async()=>{}};
    createMediaStreamSource(){return {connect(){}};}
    resume(){}
    close(){}
   },
   AudioWorkletNode:class{
    port={onmessage:(_event:{data:unknown})=>{},postMessage:()=>{
     this.port.onmessage({data:new Float32Array(128).fill(.001)});
     this.port.onmessage({data:{flushed:true}});
    }};
    connect(){Object.assign(window,{feed:(data:unknown)=>this.port.onmessage({data})});setTimeout(()=>{
     this.port.onmessage({data:new Float32Array(32000).fill(.1)});
     this.port.onmessage({data:new Float32Array(16000)});
    },0);}
    disconnect(){}
   },
  });
 });
 await page.goto(server.url.toString());
}
for(const action of ['cancel','stop'] as const)test('late snapshots after '+action+' have no audio',async()=>{
 const page=await browser.newPage();
 try{
  await openFixture(page);
  const late=await page.evaluate(async action=>{
   const signal=new AbortController().signal;
   const capture=await (window as any).startCapture(signal,()=>{});
   (window as any).feed(new Float32Array(16000).fill(.1));
   await capture[action]();
   return capture.recent(signal);
  },action);
  expect(late).toBeUndefined();
 }finally{await page.close();}
});
async function record(page:Page){
 await openFixture(page);
 await page.locator('#prompt').evaluate(el=>(el as HTMLTextAreaElement).setSelectionRange(5,10));
 await page.getByLabel('Start dictation').click();
 await page.getByLabel('Stop dictation').waitFor();
}
test('with preview off only Stop sends one flushed WAV, preserving repetition, selection and caret',async()=>{
 const page=await browser.newPage();
 const requests:number[]=[];
 await page.route('**/transcriptions',route=>{
  requests.push(route.request().postDataBuffer()!.length);
  return route.fulfill({json:{ok:true,text:spoken,modelId:'external',audioMs:3008,elapsedMs:10}});
 });
 try{
  await page.addInitScript(()=>localStorage.setItem("deck.handy.livePreview","off"));
  await record(page);
  await page.waitForTimeout(80);
  expect(requests).toEqual([]);
  await page.getByLabel('Stop dictation').click();
  await page.getByLabel('Start dictation').waitFor({state:'visible'});
  await page.waitForFunction(()=>document.activeElement?.id==='prompt');
  expect(requests).toEqual([44+48128*2]);
  expect(await page.locator('#prompt').inputValue()).toBe('left '+spoken+' right');
  expect(await page.locator('#prompt').evaluate(el=>(el as HTMLTextAreaElement).selectionStart)).toBe(5+spoken.length);
 }finally{await page.close();}
});

test('Settings shows a cleanup warning only for the affected successful Test',async()=>{
 const page=await browser.newPage();
 try{
  page.setDefaultTimeout(2000);
  let warned=true;
  await page.route('**/dictation/test',route=>route.fulfill({json:{
   enabled:true,available:true,state:'verified',models:[],
   cleanupWarning:warned?'dictation-unsafe-path':undefined,
  }}));
  await page.goto(new URL('/settings',server.url).href);
  const check=page.getByRole('button',{name:'Test',exact:true});
  await check.click();
  await page.getByText('Verified',{exact:true}).waitFor();
  const warning=page.getByText(/temporary audio/i);
  await warning.waitFor();
  warned=false;
  await check.click();
  await warning.waitFor({state:'detached'});
 }finally{await page.close();}
});

test('Settings keeps the test failure and cleanup warning after refreshing',async()=>{
 const page=await browser.newPage();
 try{
  page.setDefaultTimeout(2000);
  await page.route('**/dictation/test',route=>route.fulfill({
   status:502,json:{ok:false,code:'dictation-engine-failed',cleanupWarning:'dictation-unsafe-path'},
  }));
  await page.goto(new URL('/settings',server.url).href);
  const check=page.getByRole('button',{name:'Test',exact:true});
  await check.click();
  await check.click({trial:true});
  await page.getByText(/Handy can load the model/i).waitFor();
  await page.getByText(/temporary audio/i).waitFor();
 }finally{await page.close();}
});

for(const mode of ['off','successful preview','failed preview','both failed','provider preview','provider final','provider both'])test('cleanup warning with '+mode,async()=>{
 const preview=mode!=='off'&&mode!=='provider final';
 const finalFailed=mode==='both failed'||mode==='provider final'||mode==='provider both';
 const page=await browser.newPage();
 let uploads=0;
 try{
  if(!preview)await page.addInitScript(()=>localStorage.setItem('deck.handy.livePreview','off'));
  await page.route('**/transcriptions',route=>{
   uploads++;
   if(mode==='provider both'||mode==='provider final'||(mode==='provider preview'&&uploads===1)){
    return route.fulfill({status:502,json:{ok:false,code:'dictation-engine-failed',cleanupWarning:'dictation-unsafe-path'}});
   }
   if(mode==='both failed'||(mode==='failed preview'&&uploads===1)){
    return route.fulfill({status:409,json:{ok:false,code:'dictation-unsafe-path'}});
   }
   return route.fulfill({json:{ok:true,text:preview&&uploads===1?'partial':spoken,code:uploads===1?'dictation-unsafe-path':undefined}});
  });
  await record(page);
  const warning=page.getByText(/temporary audio/i);
  if(preview){
   await warning.waitFor();
   expect(await page.locator('#prompt').inputValue()).toBe('left right');
   await feed(page,8);
  }
  await page.getByLabel('Stop dictation').click();
  await page.getByLabel('Start dictation').click({trial:true});
  if(!finalFailed)await page.waitForFunction(()=>document.activeElement?.id==='prompt');
  expect(await page.locator('#prompt').inputValue()).toBe(finalFailed?'left right':'left '+spoken+' right');
  expect(uploads).toBe(preview?2:1);
  await warning.waitFor();
  expect(await page.getByText(/Handy can load the model/i).count()).toBe(finalFailed&&mode!=='both failed'?1:0);
  if(mode==='off'||mode==='provider final'){
   for(const name of ['Toggle sending','Toggle sending','Navigate']){
    await page.getByRole('button',{name}).click();
    expect(await warning.isVisible()).toBe(true);
   }
   if(mode==='off')await page.getByRole('button',{name:'Switch session'}).click();
   else await page.getByLabel('Start dictation').click();
   await warning.waitFor({state:'detached'});
  }
 }finally{await page.close();}
});

for(const action of ['Cancel','Navigate'])test(action+' discards a late response without replay',async()=>{
 const page=await browser.newPage();
 try{
  await page.addInitScript(()=>{
   localStorage.setItem('deck.handy.livePreview','off');
   const real=window.fetch;
   Object.assign(window,{uploads:0,fetch:(url:string,init:RequestInit)=>{
    if(!url.endsWith('/transcriptions'))return real(url,init);
    (window as any).uploads++;
    return new Promise(resolve=>Object.assign(window,{finish:()=>resolve(Response.json({ok:true,text:'late',code:'dictation-unsafe-path'}))}));
   }});
  });
  await record(page);
  await page.getByLabel('Stop dictation').click();
  await page.waitForFunction(()=>!!(window as any).finish);
  await page.getByRole('button',{name:action}).click();
  await page.locator('#prompt').fill('new edit');
  await page.evaluate(()=>(window as any).finish());
  await page.waitForFunction(()=>!(document.querySelector('[aria-label="Start dictation"]') as HTMLButtonElement).disabled);
  expect(await page.locator('#prompt').inputValue()).toBe('new edit');
  expect(await page.getByText(/temporary audio/i).count()).toBe(0);
  expect(await page.evaluate(()=>(window as any).uploads)).toBe(1);
 }finally{await page.close();}
});

test('a busy host leaves the microphone closed until a retry',async()=>{
 const page=await browser.newPage();
 try{
  await page.route('**/api/dictation',route=>route.fulfill({json:{enabled:true,available:true,active:true,models:[],state:'unverified'}}));
  await page.addInitScript(()=>{
   Object.defineProperty(navigator.mediaDevices,'getUserMedia',{value:async()=>{
    Object.assign(window,{asked:true});
    throw Error('unexpected permission request');
   }});
  });
  await page.goto(server.url.toString());
  await page.getByLabel('Start dictation').click();
  await page.locator('.dictation-status').getByRole('button',{name:'Dictation settings'}).waitFor({timeout:1500});
  expect(await page.evaluate(()=>!!(window as any).asked)).toBe(false);
 }finally{await page.close();}
});

async function feed(page:Page,seconds:number){
 await page.evaluate(n=>(window as any).feed(new Float32Array(16000*n).fill(.25)),seconds);
}
test('rolling snapshots replace each other without editing the draft or trimming the final WAV',async()=>{
 const page=await browser.newPage();
 const sizes:number[]=[];
 try{
  await page.route('**/transcriptions',route=>{
   sizes.push(route.request().postDataBuffer()!.length);
   return route.fulfill({json:{ok:true,text:['first','recent',spoken][sizes.length-1]}});
  });
  await record(page);
  const preview=page.getByTestId('dictation-preview');
  await preview.filter({hasText:'first'}).waitFor();
  await feed(page,11);
  await preview.filter({hasText:'recent'}).waitFor();
  expect(await preview.textContent()).not.toContain('first');
  expect(await page.locator('#prompt').inputValue()).toBe('left right');
  await page.getByLabel('Stop dictation').click();
  await page.waitForFunction(()=>document.activeElement?.id==='prompt');
  expect(sizes).toEqual([44+3*32000,44+8*32000,44+14*32000+256]);
  expect(await page.locator('#prompt').inputValue()).toBe('left '+spoken+' right');
 }finally{await page.close();}
});

async function holdPreview(page:Page){
 await page.addInitScript(()=>{
  const real=window.fetch;
  const w=window as any;
  w.previews=0;
  w.fetch=(url:string,init:RequestInit)=>{
   if(!String(url).endsWith('/transcriptions')||w.signal?.aborted)return real(url,init);
   w.previews++;
   w.signal=init?.signal;
   return new Promise(resolve=>w.release=()=>resolve(Response.json({ok:true,text:'obsolete'})));
  };
 });
 await record(page);
 await page.waitForFunction(()=>!!(window as any).release);
}
test('Stop aborts pending preview and drains explicit host busy without replaying accepted audio',async()=>{
 const page=await browser.newPage();
 try{
  await holdPreview(page);
  await feed(page,12);
  // Keep Playwright's WAV transfer time out of the host drain deadline.
  await page.evaluate(text=>{
   const real=window.fetch;
   const sizes:number[]=[];
   const fetch=async(url:RequestInfo|URL,init?:RequestInit):Promise<Response>=>{
    if(!String(url).endsWith('/transcriptions')||!(window as any).signal.aborted)return real(url,init);
    sizes.push((await new Request(url,init).arrayBuffer()).byteLength);
    return sizes.length<5?Response.json({ok:false,code:'dictation-busy'},{status:429}):Response.json({ok:true,text});
   };
   Object.assign(window,{sizes,fetch});
  },spoken);
  await page.getByLabel('Stop dictation').click();
  await page.waitForFunction(()=>document.activeElement?.id==='prompt');
  expect(await page.evaluate(()=>{const w=window as any;w.release();return [w.previews,w.signal.aborted];})).toEqual([1,true]);
  expect(await page.evaluate(()=>(window as any).sizes)).toEqual(Array(5).fill(44+15*32000+256));
  expect(await page.locator('#prompt').inputValue()).toBe('left '+spoken+' right');
 }finally{await page.close();}
});

for(const action of ['Navigate','limit','pagehide'])test(action+' invalidates outstanding provisional text',async()=>{
 const page=await browser.newPage();
 try{
  await holdPreview(page);
  if(action==='Navigate')await page.getByText(action).click();
  else await page.evaluate(action=>{
   if(action==='limit')(window as any).feed({limit:true});
   else window.dispatchEvent(new Event('pagehide'));
  },action);
  expect(await page.evaluate(()=>{const w=window as any;w.release();return w.signal.aborted;})).toBe(true);
  expect(await page.getByTestId('dictation-preview').count()).toBe(0);
  expect(await page.locator('#prompt').inputValue()).toBe('left right');
 }finally{await page.close();}
});

test('hidden tab can finish inference without taking another control’s focus or setting the caret',async()=>{
 const page=await browser.newPage();
 try{
  await page.addInitScript(()=>localStorage.setItem('deck.handy.livePreview','off'));
  await record(page);
  const request=Promise.withResolvers<void>();
  await page.route('**/transcriptions',async route=>{
   await request.promise;
   await route.fulfill({json:{ok:true,text:spoken}});
  });
  await page.getByLabel('Stop dictation').click();
  await page.getByText('Navigate').focus();
  await page.evaluate(()=>{
   Object.defineProperty(document,'hidden',{value:true});
   document.dispatchEvent(new Event('visibilitychange'));
   (document.querySelector('textarea') as any).setSelectionRange=()=>Object.assign(window,{moved:true});
  });
  request.resolve();
  await page.waitForFunction(()=>document.querySelector('textarea')!.value!=='left right');
  expect(await page.evaluate(()=>!!(window as any).moved)).toBe(false);
  expect(await page.getByText('Navigate').evaluate(el=>document.activeElement===el)).toBe(true);
 }finally{await page.close();}
});

test('slow preview expires, ignores late results and suspends further snapshots',async()=>{
 const page=await browser.newPage();
 try{
  await page.clock.install();
  await holdPreview(page);
  await page.clock.fastForward(5200);
  expect(await page.evaluate(()=>{const w=window as any;w.release();return w.signal.aborted;})).toBe(true);
  let uploads=0;
  await page.route('**/transcriptions',route=>{uploads++;return route.fulfill({json:{ok:true,text:spoken}});});
  await feed(page,10);
  await page.clock.runFor(150);
  expect(await page.getByTestId('dictation-preview').count()).toBe(0);
  expect(uploads).toBe(0);
  await page.getByLabel('Stop dictation').click();
  await page.waitForFunction(()=>document.activeElement?.id==='prompt');
  expect(uploads).toBe(1);
 }finally{await page.close();}
});

test('proxy failures suspend previews and never replay a final upload',async()=>{
 const page=await browser.newPage();
 let uploads=0;
 try{
  await page.route('**/transcriptions',route=>{
   uploads++;
   return route.fulfill({status:502,contentType:'text/html',body:'<html>private proxy detail</html>'});
  });
  const response=page.waitForResponse('**/transcriptions');
  await record(page);
  await response;
  await feed(page,10);
  await page.waitForTimeout(100);
  expect(uploads).toBe(1);
  await page.getByLabel('Stop dictation').click();
  await page.getByText(/proxy/).waitFor();
  expect(await page.locator('.dictation-status').textContent()).not.toContain('private proxy detail');
  expect(uploads).toBe(2);
  expect(await page.locator('#prompt').inputValue()).toBe('left right');
 }finally{await page.close();}
});

for(const status of [429,502])test('no replay for '+(status===429?'busy without a pending preview':'an ambiguous rejection during preview cancellation'),async()=>{
 const page=await browser.newPage();
 let attempts=0;
 try{
  await page.route('**/transcriptions',route=>{
   attempts++;
   return route.fulfill({status,json:{ok:false,code:'dictation-busy'}});
  });
  if(status===429){
   await page.addInitScript(()=>localStorage.setItem('deck.handy.livePreview','off'));
   await record(page);
  }else await holdPreview(page);
  await page.getByLabel('Stop dictation').click();
  await page.getByRole('button',{name:'Dictation settings'}).waitFor();
  expect(attempts).toBe(1);
  expect(await page.locator('#prompt').inputValue()).toBe('left right');
 }finally{await page.close();}
});

// Packaged UI with WebAudio capture and an HTTP double after authenticated host checks.
const assert = require('node:assert/strict');
const path = require('node:path');
const {chromium} = require('playwright');
const {run, fakeModelId} = require('./fixtures/dictation.cjs');

run('browser', ({serve, result, out}) => serve(async ({url, base}) => {
 const browser = await chromium.launch({executablePath:process.env.DECK2_CHROMIUM, headless:true,
   args:['--no-sandbox','--autoplay-policy=no-user-gesture-required']});
 const desktop = {width:1440,height:1000}, mobile = {width:390,height:844};
 let release;
 try {
  const context = await browser.newContext({viewport:desktop,serviceWorkers:'block'});
  await context.addInitScript(()=>{
   const mic = window.__mic = {count:0,stops:0,defer:false,resolve:null,silent:false};
   window.AudioWorkletNode = class extends AudioWorkletNode {
    constructor(...args) {
     super(...args);
     window.__captureNode=this;
     mic.frames=0;
     this.port.addEventListener('message',({data})=>{
      if(data instanceof Float32Array) mic.frames+=data.length;
     });
    }
   };
   Object.defineProperty(navigator.mediaDevices,'getUserMedia',{value:async()=>{
    mic.count++;
    if(mic.defer) await new Promise(resolve=>mic.resolve=resolve);
    const audio = new AudioContext({sampleRate:48000});
    const osc = audio.createOscillator(), gain = audio.createGain(), dest = audio.createMediaStreamDestination();
    osc.frequency.value=440;
    gain.gain.value=mic.silent?0:.1;
    osc.connect(gain);
    gain.connect(dest);
    osc.start();
    await audio.resume();
    for(const track of dest.stream.getTracks()){
     const stop=track.stop.bind(track);
     track.stop=()=>{
      if(track.readyState==='ended') return;
      mic.stops++;
      stop();
      void audio.close();
     };
    }
    return dest.stream;
   }});
  });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  let errors = 0, sends = 0, uploads = 0;
  page.on('pageerror', () => errors++);
  page.on('request', r => {if (r.url() === base+'/api/commands' && r.method() === 'POST') sends++;});
  await page.goto(url);
  await page.waitForFunction(() => document.querySelector('.sidebar .project-new')?.disabled === false);
  const api = base+'/api/dictation';
  const real = await page.request.get(api);
  assert.equal(real.status(),200);
  assert.equal((await real.json()).state,'disabled');
  const setup = await page.request.get(api+'/setup',{headers:{Origin:base}});
  assert.equal(setup.status(),200,'Local manager can query setup capabilities');
  assert.deepEqual(await setup.json(),{canInstall:false,canOpen:false},
    'Invalid host override must block both actions');
  const invalid = await page.request.put(api+'/settings',{headers:{Origin:base},data:{enabled:true,selected:null}});
  assert.equal(invalid.status(),200);
  assert.equal((await invalid.json()).state,'invalid');
  const bad = await page.request.post(api+'/transcriptions',{headers:{Origin:base,'Content-Type':'text/plain'},data:'x'});
  assert.equal(bad.status(),415);
  result.checks.push('Authenticated packaged host rejected absent override and unsupported upload');

  const button = (name,within=page) => within.getByRole('button',{name,exact:true});
  const prompt = page.locator('#prompt');
  const draft = value => page.waitForFunction(v => document.querySelector('#prompt')?.value === v,value);
  const sessionName = page.getByLabel('Session name',{exact:true});
  const session = async title => {
   await button('New session in project').press('Enter');
   await sessionName.fill(title);
   await button('Create session').click();
   await sessionName.waitFor({state:'hidden'});
   await page.getByRole('heading',{name:title,exact:true}).waitFor();
  };
  await session('Dictation one');
  const spoken = 'Sí, go. Sí, go.';
  const provisional = 'Unfinished preview';
  let transcript = spoken, lastAudioMs = 0;
  const summary = {enabled:false,available:false,state:'disabled',active:false,selected:null,
    platform:'linux',arch:'x86_64',legacyLanguage:'es',models:[]};
  const model = {id:fakeModelId,label:'Parakeet Ultra',downloaded:true,downloading:false,languages:['es']};
  let gate, cleanup = 0, installs = 0, opens = 0;
  await page.route(/\/api\/dictation(?:\/.*)?$/, async route => {
   const req = route.request(), endpoint = req.url().slice(api.length);
   let json = summary;
   switch (endpoint) {
    case '': break;
    case '/setup':
     assert.equal(req.method(),'GET');
     json = {canInstall:!installs,canOpen:!!installs};
     break;
    case '/install':
    case '/open':
     assert.equal(req.method(),'POST');
     assert.deepEqual(req.postDataJSON(),{confirm:true});
     if (endpoint==='/install') {
      assert.equal(++installs,1);
      summary.path='/home/fixture/Applications/Handy.AppImage';
     } else {
      assert.equal(installs,1);
      assert.equal(++opens,1);
     }
     json = {ok:true};
     break;
    case '/settings': {
     assert.equal(req.method(),'PUT');
     const prefs = req.postDataJSON();
     assert.deepEqual(Object.keys(prefs).sort(),['enabled','selected']);
     const available = prefs.enabled && summary.models.length>0;
     Object.assign(summary,prefs,{available,state:!prefs.enabled?'disabled':available?'unverified':'no-models'});
     delete summary.lastRun;
     break;
    }
    case '/refresh':
     if (!summary.enabled || !opens) break;
     Object.assign(summary,{available:summary.enabled,state:summary.enabled?'unverified':'disabled',models:[model,
       {...model,id:'pending',label:'Pending',downloaded:false,downloading:true}]});
     break;
    case '/test':
     Object.assign(summary,{state:'verified',lastRun:{modelId:model.id,audioMs:1000,elapsedMs:20}});
     break;
    case '/legacy/preview':
     json = {items:[{name:'Legacy fixture',bytes:42}],bytes:42,token:'preview'};
     break;
    case '/legacy/cleanup':
     assert.deepEqual(req.postDataJSON(),{token:'preview'});
     cleanup++;
     json = {items:[],bytes:0,token:'empty'};
     break;
    case '/transcriptions': {
     uploads++;
     assert.equal(req.method(),'POST');
     assert.equal(req.headers()['content-type'],'audio/wav');
     assert(!Object.keys(req.headers()).some(k=>k.startsWith('x-deck-dictation')));
     const wav = req.postDataBuffer();
     assert.equal(wav.toString('ascii',0,4),'RIFF');
     assert.equal(wav.toString('ascii',8,16),'WAVEfmt ');
     assert.deepEqual([20,22,34].map(i=>wav.readUInt16LE(i)),[1,1,16]);
     assert.equal(wav.readUInt32LE(24),16000);
     assert.equal(wav.readUInt32LE(40),wav.length-44);
     assert(wav.subarray(44).some(x=>x));
     lastAudioMs = Math.floor((wav.length-44)/32);
     json = {ok:true,text:transcript,modelId:model.id,audioMs:lastAudioMs,elapsedMs:20};
     const pending = gate;
     if (pending) await pending;
     break;
    }
    default: throw Error('Unexpected dictation request');
   }
   await route.fulfill({json});
  });

  const start = button('Start dictation'), stop = button('Stop dictation');
  const shot = name => page.screenshot({path:path.join(out,name+'.png')});
  const settings = page.locator('.handy-settings');
  const state = value => settings.locator('[data-state="'+value+'"]').waitFor();
  await start.click();
  await state('disabled');
  const toggle = settings.getByRole('switch',{name:'Handy'});
  const install = button('Install Handy',settings);
  await install.click();
  const confirmation = settings.getByRole('dialog');
  await button('Cancel',confirmation).click();
  assert.equal(installs,0);
  await install.click();
  await button('Install Handy',confirmation).click();
  await button('Open Handy',settings).waitFor();
  assert.equal(installs,1);
  assert.equal(await toggle.isChecked(),false);
  assert.equal(opens,0);
  await toggle.click();
  await state('no-models');
  assert(await button('Test',settings).isDisabled());
  const launched = page.waitForResponse(r=>r.url()===api+'/open');
  await button('Open Handy',settings).click();
  await launched;
  assert.equal(opens,1);
  await toggle.and(page.locator(':enabled')).waitFor();
  await page.evaluate(()=>window.dispatchEvent(new Event('focus')));
  await state('unverified');
  assert.equal(summary.selected,null);
  result.checks.push('Simulated install required confirmation, preserved disabled state and refreshed models on return from Handy');
  await button('Refresh',settings).click();
  await state('unverified');
  const select = settings.getByRole('combobox',{name:'Dictation model'});
  assert(await select.locator('option[value=pending]').isDisabled());
  const choose = async value => {
   const response = page.waitForResponse(r=>r.url()===api+'/settings');
   await select.selectOption(value);
   await response;
   assert.equal(summary.selected,value || null);
  };
  await choose(model.id);
  await button('Test',settings).click();
  await state('verified');
  const live = settings.getByRole('checkbox',{name:'Live preview'});
  assert(await live.isChecked());
  await shot('desktop-settings');
  await choose('');
  await state('unverified');
  assert.equal(await page.evaluate(()=>window.__mic.count),0);
  const preview = button('Preview cleanup',settings);
  await preview.click();
  const dialog = page.getByRole('dialog',{name:/Delete legacy/});
  await dialog.waitFor();
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  assert.equal(cleanup,0);
  await preview.click();
  await button('Delete files',dialog).click();
  await settings.getByText(/No eligible legacy/).waitFor();
  assert.equal(cleanup,1);
  await button('Close settings').click();
  await page.locator('.settings-modal').waitFor({state:'hidden'});
  result.checks.push('Setup before microphone, Tools model eligibility, override, Test, default and cleanup confirmation');

  const record = async () => {
   await start.click();
   await stop.waitFor();
   await page.waitForFunction(()=>window.__mic.frames >= window.__captureNode.context.sampleRate * 0.4);
  };
  const stopAndHold = async () => {
   gate = new Promise(resolve=>{release=resolve;});
   const request = page.waitForRequest(api+'/transcriptions');
   await stop.click();
   await request;
   await page.getByText('Transcribing on host…',{exact:true}).waitFor();
  };
  const pendingUpload = async () => {
   await record();
   await stopAndHold();
  };
  const finish = () => {release(); gate=undefined;};
  await prompt.fill('left right');
  await prompt.evaluate(e=>{e.focus();e.setSelectionRange(5,10);});
  await record();
  await page.locator('.dictation-meter').waitFor();
  const recorder = await page.locator('.dictation-status').boundingBox();
  const input = await prompt.boundingBox();
  assert(recorder.y+recorder.height <= input.y,'Recorder overlaps text input');
  await shot('desktop-recording');
  await stop.click();
  await draft('left '+spoken+' right');
  assert(await prompt.evaluate((e,pos)=>e===document.activeElement && e.selectionStart===pos,5+spoken.length));
  await record();
  await page.evaluate(()=>window.__captureNode.port.onmessage({data:{limit:true}}));
  await button('Transcribe recording').click();
  await draft('left '+spoken+' '+spoken+' right');
  await pendingUpload();
  await prompt.fill('new edit');
  finish();
  await draft('new edit '+spoken);
  assert.equal(uploads,3);
  result.checks.push('One PCM16 WAV per stop, selection and repetitions preserved, caret, limit and intervening edits');

  const stops = () => page.evaluate(()=>window.__mic.stops);
  const stopped = n => page.waitForFunction(before=>window.__mic.stops>before,n);
  const latePermission = async cancel => {
   const n = await stops();
   await page.evaluate(()=>window.__mic.defer=true);
   await start.click();
   await page.getByText('Opening microphone…',{exact:true}).waitFor();
   await cancel();
   await page.evaluate(()=>{window.__mic.defer=false;window.__mic.resolve();});
   await stopped(n);
  };
  await prompt.fill('preserved');
  await record();
  await page.keyboard.press('Escape');
  await page.waitForFunction(()=>document.activeElement?.getAttribute('aria-label')==='Start dictation');
  await latePermission(()=>button('Cancel').click());
  for (const event of ['pagehide','visibilitychange']) {
   await record();
   const n = await stops();
   await page.evaluate(type=>{
    if(type==='pagehide') window.dispatchEvent(new Event(type));
    else {
     Object.defineProperty(document,'hidden',{configurable:true,value:true});
     document.dispatchEvent(new Event(type));
     delete document.hidden;
    }
   },event);
   await stopped(n);
   await page.getByText('Recording interrupted. Your draft is kept.',{exact:true}).waitFor();
  }
  await page.evaluate(()=>window.__mic.silent=true);
  await record();
  await stop.click();
  await page.getByText('No speech detected. Try again.',{exact:true}).waitFor();
  await page.evaluate(()=>window.__mic.silent=false);
  assert.equal(uploads,3);
  assert.equal(await prompt.inputValue(),'preserved');
  result.checks.push('Escape focus, deferred permission, page interruption and silence without upload');

  const previewText = page.getByTestId('dictation-preview');
  const recordPreview = async expected => {
   transcript = provisional;
   await record();
   await previewText.filter({hasText:provisional}).waitFor();
   assert.equal(await prompt.inputValue(),expected);
   assert.equal(sends,0);
  };
  await recordPreview('preserved');
  const snapshotMs = lastAudioMs;
  await page.waitForFunction(ms=>window.__mic.frames >= window.__captureNode.context.sampleRate*(ms/1000+0.5),snapshotMs);
  const beforeFinal = uploads;
  transcript = spoken;
  await stopAndHold();
  await previewText.waitFor({state:'hidden'});
  assert.equal(await prompt.inputValue(),'preserved');
  assert(lastAudioMs>snapshotMs,'Stop must include audio recorded after the preview');
  finish();
  await draft('preserved '+spoken);
  assert.equal(uploads,beforeFinal+1);
  await prompt.fill('preserved');
  result.checks.push('Preview stays outside the draft and clears before a longer final WAV inserts once');

  await session('Dictation two');
  await draft('');
  await button('Dictation one').click();
  await draft('preserved');
  await pendingUpload();
  await button('Dictation two').click();
  await page.getByRole('heading',{name:'Dictation two',exact:true}).waitFor();
  await draft('');
  await prompt.fill('second draft');
  finish();
  await button('Dictation one').click();
  await draft('preserved');
  await button('Dictation two').click();
  await draft('second draft');
  const nav = name=>page.getByRole('navigation',{name:'Workspace'}).getByRole('button',{name:new RegExp('^'+name)}).click();
  await page.setViewportSize(mobile);
  await nav('Chat');
  await prompt.fill('navigation draft');
  assert.equal(uploads,beforeFinal+2);
  await recordPreview('navigation draft');
  await prompt.fill('mobile edit');
  const beforeCancel = uploads;
  let n = await stops();
  await nav('Files');
  await stopped(n);
  await nav('Chat');
  await previewText.waitFor({state:'hidden'});
  await draft('mobile edit');
  assert.equal(uploads,beforeCancel);
  transcript = spoken;
  await prompt.fill('navigation draft');
  await latePermission(()=>nav('Team'));
  await nav('Chat');
  await pendingUpload();
  await nav('Files');
  await prompt.waitFor({state:'hidden'});
  finish();
  await page.setViewportSize(desktop);
  await prompt.waitFor();
  await draft('navigation draft');
  await record();
  n = await stops();
  await button('Open Review').click();
  await stop.waitFor();
  assert.equal(await stops(),n);
  await page.setViewportSize(mobile);
  await stopped(n);
  await nav('Chat');
  await draft('navigation draft');
  result.checks.push('Session isolation, mobile hide, late permission and upload, visible desktop inspector and breakpoint cancellation');

  await page.setViewportSize(desktop);
  await page.getByRole('button',{name:'Open Review',exact:true,expanded:true}).click();
  await page.locator('#session-inspector').waitFor({state:'hidden'});
  await record();
  n = await stops();
  await button('New session in project').press('Enter');
  await sessionName.waitFor();
  await stopped(n);
  await page.keyboard.press('Escape');
  await sessionName.waitFor({state:'hidden'});
  await draft('navigation draft');
  summary.enabled=false;
  summary.available=false;
  summary.state='disabled';
  await start.click();
  await state('disabled');
  await page.emulateMedia({reducedMotion:'reduce'});
  await button('Chat',page.locator('.settings-nav')).click();
  await button('Agents & tools',page.locator('.settings-nav')).click();
  await page.setViewportSize(mobile);
  await button('Back to settings').waitFor();
  await state('disabled');
  await shot('mobile-settings');
  await toggle.click();
  await state('unverified');
  await toggle.click();
  await state('disabled');
  assert.equal(summary.available,false);
  await toggle.click();
  await state('unverified');
  await live.uncheck();
  await button('Close settings').click();
  await page.locator('.settings-modal').waitFor({state:'hidden'});
  for(let i=0;i<3;i++){await record();await button('Cancel').click();}
  await shot('mobile-reduced');
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth),false);
  const beforeDisabled = uploads;
  assert.equal(beforeDisabled,beforeCancel+1);
  await record();
  await page.waitForFunction(()=>window.__mic.frames >= window.__captureNode.context.sampleRate*4.5);
  assert.equal(await previewText.isVisible(),false);
  assert.equal(uploads,beforeDisabled);
  await stop.click();
  await draft('navigation draft '+spoken);
  assert.equal(uploads,beforeDisabled+1);
  result.checks.push('Mobile cancellation keeps edits and disabling Live preview defers audio until Stop');
  const full = 'é'.repeat(128*1024);
  await prompt.fill(full);
  await prompt.evaluate(e=>e.setSelectionRange(e.value.length,e.value.length));
  await record();
  await stop.click();
  await draft(full+' '+spoken);
  assert.equal(await prompt.getAttribute('aria-invalid'),'true');
  assert.equal(uploads,beforeDisabled+2);
  assert.equal(errors,0);
  assert.equal(sends,0);
  assert.equal((await (await page.request.get(base+'/api/workspace')).json()).receipts.length,0);
  result.checks.push('Desktop dialog cancellation, mobile tools, reduced motion, repeated cancellation and oversized UTF-8 draft kept without dispatch');
 } finally {
  release?.();
  await browser.close();
 }
})).catch(error => {console.error(error);process.exitCode=1;});

import {afterAll, beforeAll, expect, test} from 'bun:test';
import {chromium, type Browser, type Page} from 'playwright';
import {API} from './api';

let browser: Browser;
let server: ReturnType<typeof Bun.serve>;

beforeAll(async () => {
 const fixture = await Bun.build({
  entrypoints: ['./settings-search-fixture.tsx'],
  files: {'./settings-search-fixture.tsx': `
   import React, {useState} from 'react';
   import {createRoot} from 'react-dom/client';
   import {Appearance, AgentSettings} from './frontend/src/appearance';
   import {RtkSettings} from './frontend/src/configuration';
   import {useAutoCompact} from './frontend/src/auto-compact';
   import {useInstallDeck} from './frontend/src/install-settings';
   if(location.hash==='#early-install'){
    const event=new Event('beforeinstallprompt',{cancelable:true});
    Object.assign(event,{prompt:async()=>{
     document.body.dataset.prompt='used';
     return {outcome:'dismissed'};
    }});
    window.dispatchEvent(event);
   }
   function Fixture() {
    const [open, setOpen] = useState(true);
    return <Appearance open={open} narrow={innerWidth < 1000} installDeck={useInstallDeck()}
     resources={<AgentSettings autoCompact={useAutoCompact(false,'test')} w={{host_id:'test'}} connected={false}/>}
     notifications={{statusLabel:'Off'}} dictation={location.hash==="#handy"}
     theme="dark" font="system" chatWidth="full" onChatWidth={()=>{}} onTheme={()=>{}}
     onFont={()=>{}} onBack={()=>setOpen(false)}/>;
   }
   createRoot(document.getElementById('root')).render(location.search
    ? <RtkSettings w={{host_id:'test'}} connected /> : <Fixture/>);
  `},
  target: 'browser',
 });
 const script = await fixture.outputs[0].text();
 const css = Bun.file('frontend/src/style.css');
 server = Bun.serve({hostname:'127.0.0.1', port:0, fetch(request) {
  switch (new URL(request.url).pathname) {
   case '/fixture.js': return new Response(script, {headers:{'Content-Type':'text/javascript'}});
   case '/style.css': return new Response(css);
   case '/api/browser-device': return Response.json({available:true, remembered:false, canManageRemoteAccess:true});
   case '/': return new Response('<link rel="stylesheet" href="/style.css"><div id="root"></div><script type="module" src="/fixture.js"></script>', {headers:{'Content-Type':'text/html'}});
   default: return new Response(null, {status:404});
  }
 }});
 browser = await chromium.launch({executablePath:process.env.DECK2_CHROMIUM});
});

afterAll(async () => {
 await browser?.close();
 await server?.stop(true);
});

async function mount(width = 1280) {
 const page = await browser.newPage({viewport:{width, height:800}, reducedMotion:'reduce'});
 page.setDefaultTimeout(1500);
 await page.goto(server.url.toString());
 return page;
}

const searchBox = (page: Page) => page.getByRole('searchbox', {name:'Search settings'});
const result = (page: Page, title: string) => page.getByRole('button', {name:new RegExp('^' + title)});

test('searches settings across sections and filters the sidebar by matching settings', async () => {
 const page = await mount();
 try {
  const nav = page.getByRole('navigation', {name:'Settings sections'});
  for (const [query, title, section] of [
   ['  PhÓne  TAILSCALE ', 'Connect phone', 'Application'],
   ['microphone', 'Handy', 'Agents & tools'],
   ['tokens', 'RTK', 'Agents & tools'],
   ['playwright-cli', 'Playwright CLI', 'Agents & tools'],
   ['logs', 'Storage', 'Application'],
   ['zen', 'Install Deck', 'Application'],
   ['approvals', 'Answer approvals', 'Notifications'],
   ['font', 'Interface font', 'Appearance'],
   ['message box', 'Conversation width', 'Chat'],
  ]) {
   await searchBox(page).fill(query!);
   await result(page, title!).waitFor();
   expect(await nav.getByRole('button').allTextContents()).toEqual([section!]);
  }
 } finally { await page.close(); }
});

// Protects one-use prompts arriving while the app is still starting and retry after dismissal.
test('Install Deck retains an early prompt and switches to options until a new prompt arrives',async()=>{
 const page=await browser.newPage();
 page.setDefaultTimeout(2300);
 try{
  await page.goto(server.url.href+'#early-install');
  await page.getByRole('button',{name:'Application',exact:true}).click();
  const card=page.locator('[data-setting-id="install-deck"]');
  const install=card.getByRole('button',{name:'Install',exact:true});
  await install.click();
  expect(await page.locator('body').getAttribute('data-prompt')).toBe('used');
  await card.getByRole('region').waitFor();
  expect(await install.count()).toBe(0);
  await page.evaluate(()=>{
   const event=Object.assign(new Event('beforeinstallprompt',{cancelable:true}),{
    prompt:async()=>{throw new Error('unavailable')},
   });
   window.dispatchEvent(event);
  });
  await install.click();
  await card.getByRole('region').waitFor();
  expect(await install.count()).toBe(0);
  await page.evaluate(()=>window.dispatchEvent(new Event('appinstalled')));
  await card.getByRole('button',{name:'Installed',exact:true}).waitFor();
  expect(await card.getByRole('region').isVisible()).toBe(false);
 }finally{await page.close()}
},12000);

// Protects the Firefox/Zen fallback and keeps launch capabilities out of the downloaded shortcut.
test('Install Deck offers repeatable Firefox and Zen options and a root-only Mac shortcut',async()=>{
 const page=await browser.newPage({userAgent:'Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:158.0) Gecko/20100101 Firefox/158.0'});
 page.setDefaultTimeout(2500);
 try{
  await page.goto(server.url.href+'#private-fragment');
  await page.getByRole('button',{name:'Application',exact:true}).click();
  const card=page.locator('[data-setting-id="install-deck"]');
  const toggle=card.getByRole('button',{name:/options/i});
  await toggle.press('Enter');
  const panel=card.getByRole('region');
  await panel.waitFor();
  expect(await panel.innerText()).toContain('Zen');
  const [download]=await Promise.all([
   page.waitForEvent('download'),
   panel.getByRole('button',{name:/Download Deck.webloc/}).click(),
  ]);
  expect(download.suggestedFilename()).toBe('Deck.webloc');
  const xml=await Bun.file(await download.path()).text();
  expect(xml).toContain('<string>'+server.url.href+'</string>');
  expect(xml).not.toContain('private-fragment');
  await toggle.click();
  await panel.waitFor({state:'hidden'});
  await toggle.click();
  await panel.waitFor();
 }finally{await page.close()}
},12000);

test('opens an asynchronous setting from the sidebar and highlights the real target', async () => {
 const page = await mount();
 try {
  await searchBox(page).fill('tailscale');
  await page.getByRole('button', {name:'Application', exact:true}).click();
  await page.locator('[data-setting-id="connect-phone"].settings-search-highlight').waitFor();
  expect(await searchBox(page).inputValue()).toBe('');
  await page.getByRole('heading', {name:'Application', exact:true}).waitFor();
 } finally { await page.close(); }
});

test('jumps to an interactive setting from mobile search with Enter', async () => {
 const page = await mount(390);
 try {
  await searchBox(page).fill('message box');
  await result(page, 'Conversation width').press('Enter');
  await page.getByRole('heading', {name:'Chat', exact:true}).waitFor();
  await page.locator('[data-setting-id="conversation-width"].settings-search-highlight').getByRole('radio', {name:'Full width'}).waitFor();
  await page.getByRole('button', {name:'Back to settings'}).click();
  expect(await searchBox(page).inputValue()).toBe('');
 } finally { await page.close(); }
});

test('shows both empty states and clears search before Escape closes the dialog', async () => {
 const page = await mount();
 try {
  const dialog = page.getByRole('dialog', {name:'Settings', exact:true});
  await searchBox(page).fill('nonexistenttoolqzx');
  await page.getByText('No sections match').waitFor();
  await page.getByText(/No settings match.*nonexistenttoolqzx/).waitFor();
  await page.getByRole('button', {name:'Clear search'}).click();
  expect(await searchBox(page).inputValue()).toBe('');
  await searchBox(page).fill('nonexistenttoolqzx');
  await searchBox(page).press('Escape');
  expect(await searchBox(page).inputValue()).toBe('');
  expect(await dialog.isVisible()).toBe(true);
  await searchBox(page).press('Escape');
  await dialog.waitFor({state:'hidden'});
 } finally { await page.close(); }
});

test('installs Playwright CLI from Agents & tools and shows the detected binary', async () => {
 const page = await browser.newPage();
 const update = {state:'not_installed'};
 const existing = ['codebase-memory','rtk','context7'].map(id => ({id, enabled:false, installed:false, version:null, update}));
 const binaryPath = '/home/fixture/.local/bin/playwright-cli';
 await page.route('**/api/tools', route => route.fulfill({json:{api:API, tools:[
  ...existing, {id:'playwright-cli', enabled:false, installed:false, version:null, binary_path:null, update},
 ]}}));
 let installBody: unknown;
 await page.route('**/api/tools/playwright-cli', route => {
  if (route.request().method() !== 'POST') return route.abort();
  installBody = route.request().postDataJSON();
  return route.fulfill({json:{api:API, tools:[...existing, {
   id:'playwright-cli', enabled:true, installed:true, version:'1.2.3', binary_path:binaryPath,
   update:{state:'up_to_date', latest:'1.2.3'},
  }]}});
 });
 try {
  await page.goto(new URL('?tools',server.url).toString());
  const row = page.locator('[data-setting-id="playwright-cli"]');
  await row.getByRole('button', {name:'Install', exact:true}).click({timeout:1500});
  await row.getByText('Installed · 1.2.3', {exact:true}).waitFor({timeout:1500});
  await row.getByText(binaryPath, {exact:true}).waitFor({timeout:1500});
  expect(installBody).toEqual({api:API, action:'install'});
 } finally { await page.close(); }
});

test('mobile mic setup saves only host preferences, verifies inference and confirms a cleanup preview', async()=>{
 const page=await browser.newPage({viewport:{width:390,height:800},reducedMotion:'reduce'});
 page.setDefaultTimeout(1800);
 const models=[
  {id:'local',label:'Local',downloaded:true,downloading:false,languages:['es']},
  {id:'partial',label:'Partial',downloaded:true,downloading:true,languages:[]},
  {id:'absent',label:'Absent',downloaded:false,downloading:false,languages:[]},
 ];
 let preferences={enabled:false,selected:null as string|null};
 let verified=false;
 const cleanups:unknown[]=[];
 await page.route('**/api/dictation{,/**}',route=>{
  const req=route.request(),path=new URL(req.url()).pathname;
  if(path.endsWith('/settings'))preferences=req.postDataJSON();
  if(path.endsWith('/test'))verified=true;
  if(path.endsWith('/cleanup'))cleanups.push(req.postDataJSON());
  if(path.includes('/legacy/'))return route.fulfill({json:cleanups.length?{items:[],bytes:0,token:''}:{items:[{name:'old',bytes:42}],bytes:42,token:'proof'}});
  return route.fulfill({json:{...preferences,platform:'wsl',arch:'x86_64',models,active:false,
   available:preferences.enabled,state:verified?'verified':preferences.enabled?'unverified':'disabled'}});
 });
 try{
  await page.goto(new URL('#handy',server.url).toString());
  const card=page.locator('[data-setting-id="handy"]');
  await card.getByRole('switch').click();
  const select=card.getByRole('combobox');
  await select.selectOption('local');
  expect(await select.locator('option:disabled').evaluateAll(items=>items.map(i=>(i as HTMLOptionElement).value))).toEqual(['partial','absent']);
  await card.getByRole('button',{name:'Test',exact:true}).click();
  await card.locator('[data-state="verified"]').waitFor();
  expect(preferences).toEqual({enabled:true,selected:'local'});
  await select.selectOption('');
  const live=card.getByRole('checkbox',{name:'Live preview'});
  expect(await live.isChecked()).toBe(true);
  await live.uncheck();
  expect(await live.isChecked()).toBe(false);
  const preview=card.getByRole('button',{name:'Preview cleanup'});
  await preview.click();
  expect(preferences).toEqual({enabled:true,selected:null});
  const dialog=card.getByRole('dialog');
  await dialog.waitFor();
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  expect(await preview.isVisible()).toBe(true);
  expect(await preview.evaluate(button=>button===document.activeElement)).toBe(true);
  expect(cleanups).toEqual([]);
  await preview.press('Enter');
  await dialog.getByRole('button',{name:'Cancel'}).click();
  expect(cleanups).toEqual([]);
  await preview.click();
  await dialog.getByRole('button',{name:'Delete files'}).click();
  await dialog.waitFor({state:'hidden'});
  await preview.waitFor();
  await preview.and(page.locator(':focus')).waitFor({timeout:900});
  expect(cleanups).toEqual([{token:'proof'}]);
  expect(await card.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
 }finally{await page.close();}
});

test('Handy refresh recovers from missing graphics and a failed test clears verification',async()=>{
 const page=await browser.newPage({reducedMotion:'reduce'});
 page.setDefaultTimeout(1800);
 let state='display';
 await page.route('**/api/dictation{,/**}',route=>{
  const request=route.request();
  if(request.url().endsWith('/refresh')&&request.method()==='POST')state='unverified';
  if(request.url().endsWith('/test')){
   if(state==='verified'){
    state='error';
    return route.fulfill({status:504,json:{ok:false,code:'dictation-timeout'}});
   }
   state='verified';
  }
  return route.fulfill({json:{enabled:true,active:false,platform:'linux',arch:'x86_64',state,
   models:[],selected:null,available:state!=='display'}});
 });
 try{
  await page.goto(server.url.toString());
  await searchBox(page).fill('dictation');
  await result(page,'Handy').press('Enter');
  const card=page.locator('[data-setting-id="handy"]');
  const check=card.getByRole('button',{name:'Test',exact:true});
  await card.locator('[data-state="display"]').waitFor();
  expect(await check.isDisabled()).toBe(true);
  await card.getByRole('button',{name:'Refresh',exact:true}).click();
  await card.locator('[data-state="unverified"]').waitFor();
  await check.click();
  await card.locator('[data-state="verified"]').waitFor();
  await check.click();
  await card.locator('[data-state="error"]').waitFor();
  expect(await check.isEnabled()).toBe(true);
 }finally{await page.close();}
});

test('local Handy install requires confirmation and rediscovers while disabled',async()=>{
 const page=await browser.newPage({viewport:{width:360,height:800},reducedMotion:'reduce'});
 page.setDefaultTimeout(1800);
 const posts:unknown[]=[];
 let installed=false,reads=0;
 const gate=Promise.withResolvers<void>();
 await page.route('**/api/dictation{,/**}',async route=>{
  const request=route.request(),path=new URL(request.url()).pathname;
  if(request.method()!=='GET')posts.push([request.method(),path,request.postDataJSON()]);
  if(path.endsWith('/setup'))return route.fulfill({json:{canInstall:!installed,canOpen:installed}});
  if(path.endsWith('/install')){
   await gate.promise;
   installed=true;
   return route.fulfill({json:{ok:true}});
  }
  if(path.endsWith('/open'))return route.fulfill({json:{ok:true}});
  reads++;
  return route.fulfill({json:{enabled:false,active:false,platform:'macos',arch:'arm64',state:'disabled',models:[],selected:null}});
 });
 try{
  await page.goto(new URL('#handy',server.url).toString());
  const card=page.locator('[data-setting-id="handy"]');
  const install=card.getByRole('button',{name:'Install Handy',exact:true});
  await install.click();
  const dialog=card.getByRole('dialog');
  await dialog.waitFor();
  await page.keyboard.press('Escape');
  await install.and(page.locator(':focus')).waitFor();
  expect(posts).toEqual([]);
  await install.press('Enter');
  await dialog.getByRole('button',{name:'Install Handy'}).click();
  await dialog.waitFor({state:'hidden'});
  expect(await install.isDisabled()).toBe(true);
  gate.resolve();
  const open=card.getByRole('button',{name:'Open Handy',exact:true});
  await open.click();
  await page.evaluate(()=>window.dispatchEvent(new Event('focus')));
  await open.and(page.locator(':enabled')).waitFor();
  expect(reads).toBe(3);
  expect(posts).toEqual([['POST','/api/dictation/install',{confirm:true}],['POST','/api/dictation/open',{confirm:true}]]);
  expect(await card.getByRole('switch').getAttribute('aria-checked')).toBe('false');
  expect(await card.evaluate(node=>node.scrollWidth<=node.clientWidth)).toBe(true);
 }finally{gate.resolve();await page.close();}
});

test('Handy refreshes once on early return and rediscovers after a rejected launch',async()=>{
 const page=await browser.newPage({reducedMotion:'reduce'});
 page.setDefaultTimeout(1800);
 let opens=0,refreshes=0,denied=false;
 const gate=Promise.withResolvers<void>();
 await page.route('**/api/dictation{,/**}',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path.endsWith('/setup'))return denied?route.fulfill({status:403,json:{code:'remote-control-required'}}):
   route.fulfill({json:{canInstall:false,canOpen:true}});
  if(path.endsWith('/open')){
   if(++opens===1){await gate.promise;return route.fulfill({json:{ok:true}});}
   denied=true;
   return route.fulfill({status:504,json:{ok:false,code:'dictation-timeout'}});
  }
  if(path.endsWith('/refresh'))refreshes++;
  return route.fulfill({json:{enabled:true,active:false,platform:'linux',arch:'x86_64',state:'unverified',
   models:refreshes?[{id:'saved',label:'Saved',languages:[],downloaded:true,downloading:false}]:[],selected:'saved'}});
 });
 try{
  await page.goto(new URL('#handy',server.url).toString());
  const card=page.locator('[data-setting-id="handy"]');
  const open=card.getByRole('button',{name:'Open Handy',exact:true});
  await open.click();
  await page.evaluate(()=>window.dispatchEvent(new Event('focus')));
  gate.resolve();
  await card.locator('option[value="saved"]:enabled').waitFor({state:'attached'});
  expect(await card.getByRole('combobox').inputValue()).toBe('saved');
  await page.evaluate(()=>window.dispatchEvent(new Event('focus')));
  await open.click();
  await card.getByRole('alert').waitFor();
  await open.waitFor({state:'hidden'});
  expect(refreshes).toBe(1);
  expect(opens).toBe(2);
  expect(await card.getByRole('button',{name:'Install Handy'}).count()).toBe(0);
  await card.locator('summary').first().click();
  await card.getByRole('button',{name:'Copy AppImage command'}).waitFor();
 }finally{gate.resolve();await page.close();}
});

test('confirmed Handy installation survives leaving Settings and is not replayed on return',async()=>{
 const page=await browser.newPage({reducedMotion:'reduce'});
 page.setDefaultTimeout(1800);
 const gate=Promise.withResolvers<void>();
 let installs=0,installed=false,reads=0;
 await page.route('**/api/dictation{,/**}',async route=>{
  const path=new URL(route.request().url()).pathname;
  if(path.endsWith('/install')){
   installs++;
   await gate.promise;
   installed=true;
   return route.fulfill({json:{ok:true}});
  }
  if(path.endsWith('/setup'))return route.fulfill({json:{canInstall:!installed,canOpen:installed}});
  reads++;
  return route.fulfill({json:{enabled:false,active:installs>0&&!installed,state:'disabled',models:[],selected:null}});
 });
 try{
  await page.goto(new URL('#handy',server.url).toString());
  const card=page.locator('[data-setting-id="handy"]');
  await card.getByRole('button',{name:'Install Handy'}).click();
  const started=page.waitForRequest('**/api/dictation/install');
  await card.getByRole('dialog').getByRole('button',{name:'Install Handy'}).click();
  const request=await started;
  const nav=page.getByRole('navigation',{name:'Settings sections'});
  await nav.getByRole('button',{name:'Appearance'}).click();
  await card.waitFor({state:'detached'});
  await nav.getByRole('button',{name:'Agents & tools'}).click();
  await card.getByRole('switch').waitFor();
  gate.resolve();
  expect((await request.response())?.ok()).toBe(true);
  await card.getByRole('button',{name:'Refresh'}).click();
  await card.getByRole('button',{name:'Open Handy'}).waitFor();
  expect(installs).toBe(1);
  expect(reads).toBe(3);
 }finally{gate.resolve();await page.close();}
});

test('Handy install timeout rechecks eligibility without replaying installation',async()=>{
 const page=await browser.newPage({reducedMotion:'reduce'});
 page.setDefaultTimeout(1800);
 let installs=0;
 await page.route('**/api/dictation{,/**}',route=>{
  const path=new URL(route.request().url()).pathname;
  if(path.endsWith('/setup'))return route.fulfill({json:{canInstall:installs?'false':true,canOpen:false}});
  if(path.endsWith('/install')){
   installs++;
   return route.fulfill({status:504,json:{ok:false,code:'dictation-timeout'}});
  }
  return route.fulfill({json:{enabled:false,active:false,platform:'macos',arch:'arm64',state:'disabled',models:[],selected:null}});
 });
 try{
  await page.goto(new URL('#handy',server.url).toString());
  const card=page.locator('[data-setting-id="handy"]');
  const install=card.getByRole('button',{name:'Install Handy',exact:true});
  await install.click();
  await card.getByRole('dialog').getByRole('button',{name:'Install Handy'}).click();
  await card.getByRole('alert').waitFor();
  await install.waitFor({state:'hidden'});
  await card.getByRole('button',{name:'Refresh'}).click();
  await card.getByRole('button',{name:'Refresh'}).and(page.locator(':enabled')).waitFor();
  expect(installs).toBe(1);
  expect(await install.count()).toBe(0);
  await card.locator('summary').first().click();
  await card.getByRole('link').waitFor();
 }finally{await page.close();}
});

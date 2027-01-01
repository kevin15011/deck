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
   import {ForgeSettings} from './frontend/src/forge-settings';
   import {WorkspaceDialog} from './frontend/src/workspace-dialogs';
   import {RtkSettings} from './frontend/src/configuration';
   import {AutoCompactToggle,useAutoCompact} from './frontend/src/auto-compact';
   import {useInstallDeck} from './frontend/src/install-settings';
   import {readPreference, resolveQuotaRunners, resolveTerminalPosition, savePreference} from './frontend/src/preferences';
   if(location.hash==='#early-install'){
    const event=new Event('beforeinstallprompt',{cancelable:true});
    Object.assign(event,{prompt:async()=>{
     document.body.dataset.prompt='used';
     return {outcome:'dismissed'};
    }});
    window.dispatchEvent(event);
   }
   function Compaction() {
    const state=useAutoCompact(true,'test');
    return <AutoCompactToggle runner="agy" name="Antigravity" state={state} connected/>;
   }
   function Fixture() {
    const [open, setOpen] = useState(true);
    const [terminalPosition, setTerminalPosition] = useState(() => resolveTerminalPosition(readPreference('terminal-position')));
    const [quotaRunners, setQuotaRunners] = useState(() => resolveQuotaRunners(readPreference('quota-runners')));
    return <Appearance open={open} narrow={innerWidth < 1000} installDeck={useInstallDeck()}
     resources={<AgentSettings autoCompact={useAutoCompact(false,'test')} w={{host_id:'test'}} connected={false}/>}
     notifications={{statusLabel:'Off'}} dictation={location.hash==="#handy"}
     theme="dark" font="system" chatWidth="full" onChatWidth={()=>{}}
     terminalPosition={terminalPosition} onTerminalPosition={value=>{savePreference('terminal-position', value);setTerminalPosition(value);}}
     quotaRunners={quotaRunners} onQuotaRunners={value=>{savePreference('quota-runners', JSON.stringify(value));setQuotaRunners(value);}}
     onTheme={()=>{}} onFont={()=>{}} onBack={()=>setOpen(false)}/>;
   }
   function Profiles(){
    const [session,setSession]=useState(false);
    return <>
     <button onClick={()=>setSession(true)}>Assignments</button>
     {!session&&<ForgeSettings projectId="demo" trusted connected/>}
     <WorkspaceDialog open={session} session={{id:'example',contract:{revision:1,members:{lead:{runnerId:'codex',modelId:'two'}}}}}
      onClose={()=>setSession(false)} onSaved={()=>{}}/>
    </>;
   }
   const folder={id:'new',root:'/work/new',identity:'1:2'};
   createRoot(document.getElementById('root')).render(location.search==='?profiles'?<Profiles/>:location.search==='?compact' ? <Compaction/> : location.search==='?new'
    ? <WorkspaceDialog open projectId="new" project={folder} trusted={location.hash==='#trusted'} onClose={()=>{}} onSaved={()=>{}}/>
    : location.search==='?agents' ? <AgentSettings autoCompact={{}} w={{host_id:'test'}} connected/>
    : location.search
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
   ['terminal position', 'Terminal position', 'Chat'],
   ['subscription usage', 'Subscription usage', 'Chat'],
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


test('new session binds consent to the target folder and retains the draft after a failed save', async()=>{
 const page=await browser.newPage();
 page.setDefaultTimeout(1600);
 const calls:unknown[]=[];
 await page.route('**/api/models*',route=>route.fulfill({json:{runners:[{runnerId:'codex',label:'Codex',available:true,models:[{modelId:'model',label:'Model',thinkingLevels:[]}]}]}}));
 await page.route('**/api/project/trust',route=>{
  calls.push(route.request().postDataJSON());
  if(calls.length===2)return route.abort('failed');
  if(calls.length>2)return route.fulfill({json:{trusted:true}});
  return route.fulfill({status:409,json:{message:'Folder changed'}});
 });
 await page.route('**/api/sessions',route=>{
  calls.push(route.request().postDataJSON().project_id);
  return route.fulfill({status:409,json:{message:'Stopped at creation'}});
 });
 try {
  await page.goto(new URL('?new',server.url).toString());
  const title=page.getByLabel('Session name');
  await title.fill('Retain me');
  const grant=page.getByRole('radio',{name:'Trust this folder'});
  await grant.check();
  expect(calls).toEqual([]);
  await page.getByRole('button',{name:'Create session'}).click();
  await page.getByText(/Folder changed/).waitFor();
  expect(await title.inputValue()).toBe('Retain me');
  expect(calls).toEqual([{api:API,project:'/work/new',binding:{id:'new',root:'/work/new',identity:'1:2'},trusted:true}]);
  // Lost trust replies must never silently repeat a possibly revoked grant.
  await grant.check();
  await page.getByRole('button',{name:'Create session'}).click();
  await page.getByText(/Connection lost/).waitFor();
  expect(await grant.isChecked()).toBe(false);
  await page.getByRole('radio',{name:'Continue without trust'}).check();
  await page.getByRole('button',{name:'Create session'}).click();
  await page.getByText(/Stopped at creation/).waitFor();
  expect(calls.slice(2)).toEqual(['new']);
  // A confirmed grant belongs to the creation target and precedes creation
  // exactly once, even when creation fails and is retried with the same draft.
  await grant.check();
  const submit=page.getByRole('button',{name:'Create session'});
  await submit.click();
  await page.getByText(/Stopped at creation/).waitFor();
  expect(await grant.count()).toBe(0);
  await submit.click();
  await page.getByText(/Stopped at creation/).waitFor();
  expect(calls.slice(3)).toEqual([calls[0],'new','new']);
  await page.goto(new URL('?new#trusted',server.url).toString());
  await page.reload();
  await title.waitFor();
  expect(await grant.count()).toBe(0);
 } finally {await page.close();}
});

test('standalone Context Mode installs separately from runner plugins', async()=>{
 const page=await browser.newPage();
 page.setDefaultTimeout(1800);
 const tools=['codebase-memory','rtk','context7','playwright-cli'].map(id=>({id,enabled:false,installed:false,version:null,update:{state:'not_installed'}}));
 const cli={id:'context-mode-cli',enabled:false,installed:false,version:null,update:{state:'not_installed'}};
 await page.route('**/api/tools',route=>route.fulfill({json:{api:API,tools:[...tools,cli]}}));
 let body:unknown;
 await page.route('**/api/tools/context-mode-cli',route=>{
  body=route.request().postDataJSON();
  return route.fulfill({json:{api:API,tools:[...tools,{...cli,managed:true,installed:true,version:'2.0.1',binary_path:'/home/fixture/.local/bin/context-mode',update:{state:'up_to_date',latest:'2.0.1'}}]}});
 });
 try {
  await page.goto(new URL('?tools',server.url).toString());
  const row=page.locator('[data-setting-id="context-mode-cli"]');
  await row.getByRole('button',{name:'Install',exact:true}).click();
  await row.getByText('/home/fixture/.local/bin/context-mode').waitFor();
  expect(body).toEqual({api:API,action:'install'});
 } finally {await page.close();}
});

test('active runner settings submit the checked installation and project revision',async()=>{
 const page=await browser.newPage();
 page.setDefaultTimeout(1800);
 const rows=[{target:'agy',id:'native',revision:'sha',installed:'1.0',method:'native',state:'unknown'},
             {target:'codex',method:'chatgpt',state:'unknown'},
             {target:'pi',id:'pi-install',method:'terminal',state:'unknown'}];
 let body:unknown;
 let handoff:unknown;
 await page.route('**/api/runners/maintenance',route=>{
  handoff=route.request().postDataJSON();
  return route.fulfill({json:{api:API,target:'pi',revision:7,executable:'/bin/pi',phase:'terminal_handoff',
   updated:false,command:'/bin/pi update --self',detail:'Manual'}})
 });
 await page.route('**/api/runners',route=>route.fulfill({json:{revision:7,api:API,open_code:{assignment:null}}}));
 await page.route('**/api/runners/maintenance/*',route=>{
  if(route.request().url().endsWith('/updates')&&route.request().method()==='POST')body=route.request().postDataJSON();
  return route.fulfill({json:rows});
 });
 try {
  await page.goto(new URL('?agents',server.url).toString());
  const card=page.locator('[data-setting-id="runner-updates"]');
  await card.getByText(/Update in ChatGPT/).waitFor();
  expect(body).toBeUndefined();
  await card.getByRole('button',{name:'Update Antigravity',exact:true}).click();
  await page.waitForLoadState('networkidle');
  expect(body).toMatchObject({api:API,installation_id:'native',identity:'sha',expected_revision:7});
  await card.getByRole('button',{name:'Prepare native update'}).click();
  await card.getByText(/pi update --self/).waitFor();
  expect(handoff).toEqual({api:API,target:'pi',expected_revision:7});
 } finally {await page.close();}
});

test('searches and persists terminal position radio options in Chat', async () => {
 const page = await mount();
 try {
  await searchBox(page).fill('terminal position');
  await result(page, 'Terminal position').click();
  await page.getByRole('heading', {name:'Chat', exact:true}).waitFor();
  const row = page.locator('[data-setting-id="terminal-position"].settings-search-highlight');
  await row.waitFor();
  const group = row.getByRole('group', {name:'Terminal position'});
  expect(await group.getByRole('radio', {name:'Bottom'}).isChecked()).toBe(true);
  expect(await group.getByRole('radio', {name:'Right'}).isChecked()).toBe(false);
  expect(await group.getByRole('radio', {name:'Left'}).isChecked()).toBe(false);
  await group.getByRole('radio', {name:'Right'}).check();
  expect(await page.evaluate(() => localStorage.getItem('deck2.terminal-position'))).toBe('right');
  await page.reload();
  await page.getByRole('button', {name:'Chat', exact:true}).click();
  const reloaded = page.getByRole('group', {name:'Terminal position'});
  expect(await reloaded.getByRole('radio', {name:'Right'}).isChecked()).toBe(true);
  await reloaded.getByRole('radio', {name:'Left'}).check();
  expect(await page.evaluate(() => localStorage.getItem('deck2.terminal-position'))).toBe('left');
 } finally { await page.close(); }
});

test('searches and persists subscription usage checkboxes in Chat including empty selection', async () => {
 const page = await mount();
 try {
  await searchBox(page).fill('antigravity quota');
  await result(page, 'Subscription usage').click();
  await page.getByRole('heading', {name:'Chat', exact:true}).waitFor();
  const row = page.locator('[data-setting-id="subscription-usage"].settings-search-highlight');
  await row.waitFor();
  const group = row.getByRole('group', {name:'Subscription usage'});
  const claude = group.getByRole('checkbox', {name:'Claude'});
  const codex = group.getByRole('checkbox', {name:'Codex'});
  const agy = group.getByRole('checkbox', {name:'Antigravity'});
  expect(await claude.isChecked()).toBe(true);
  expect(await codex.isChecked()).toBe(true);
  expect(await agy.isChecked()).toBe(true);
  await codex.uncheck();
  expect(await page.evaluate(() => localStorage.getItem('deck2.quota-runners'))).toBe('["claude","agy"]');
  await claude.uncheck();
  await agy.uncheck();
  expect(await page.evaluate(() => localStorage.getItem('deck2.quota-runners'))).toBe('[]');
  await page.reload();
  await page.getByRole('button', {name:'Chat', exact:true}).click();
  const reloaded = page.getByRole('group', {name:'Subscription usage'});
  expect(await reloaded.getByRole('checkbox', {name:'Claude'}).isChecked()).toBe(false);
  expect(await reloaded.getByRole('checkbox', {name:'Codex'}).isChecked()).toBe(false);
  expect(await reloaded.getByRole('checkbox', {name:'Antigravity'}).isChecked()).toBe(false);
  await reloaded.getByRole('checkbox', {name:'Codex'}).check();
  expect(await page.evaluate(() => localStorage.getItem('deck2.quota-runners'))).toBe('["codex"]');
 } finally { await page.close(); }
});

test('new session model search filters OpenCode models without changing selection and saves the chosen model', async () => {
 const page = await browser.newPage();
 page.setDefaultTimeout(1600);
 const calls: unknown[] = [];
 await page.route('**/api/models*', route => route.fulfill({json: {runners: [
  {runnerId: 'opencode', label: 'OpenCode', available: true, models: [
   {modelId: 'alpha', label: 'Alpha Model', thinkingLevels: []},
   {modelId: 'beta', label: 'Beta Model', thinkingLevels: []},
   {modelId: 'gamma', label: 'Gamma Model', thinkingLevels: []},
  ]},
  {runnerId: 'codex', label: 'Codex', available: true, models: [
   {modelId: 'codex-model', label: 'Codex Model', thinkingLevels: []},
  ]},
 ]}}));
 await page.route('**/api/sessions', route => {
  calls.push(route.request().postDataJSON());
  return route.fulfill({status: 409, json: {message: 'Stopped at creation'}});
 });
 try {
  await page.goto(new URL('?new#trusted', server.url).toString());
  const model = page.getByLabel('Model', {exact: true});
  await model.waitFor();
  expect(await model.inputValue()).toBe('alpha');
  const search = page.getByRole('searchbox', {name: 'Search models'});
  await search.fill('BETA');
  expect(await model.locator('option[value=beta]').count()).toBe(1);
  expect(await model.locator('option[value=gamma]').count()).toBe(0);
  expect(await model.inputValue()).toBe('alpha');
  expect(await model.locator('option[value=alpha]').count()).toBe(1);
  await model.selectOption('beta');
  await search.fill('gamma');
  expect(await model.inputValue()).toBe('beta');
  expect(await model.locator('option[value=beta]').count()).toBe(1);
  expect(await model.locator('option[value=gamma]').count()).toBe(1);
  expect(await model.locator('option[value=alpha]').count()).toBe(0);
  await search.fill('no-such-model');
  await page.getByText('No matching models').waitFor();
  expect(await model.inputValue()).toBe('beta');
  await page.getByLabel('Session name').fill('Searchable model');
  await page.getByRole('button', {name: 'Create session'}).click();
  await page.getByText(/Stopped at creation/).waitFor();
  expect((calls[0] as {members: {lead: {modelId: string}}}).members.lead.modelId).toBe('beta');
  await page.getByLabel('Runner', {exact: true}).selectOption('codex');
  expect(await search.inputValue()).toBe('');
  expect(await model.inputValue()).toBe('codex-model');
 } finally { await page.close(); }
});

test('Lead personality saves every mode and restores the host choice after reload', async () => {
 const page = await mount();
 let mode = 'pragmatic';
 const saved: string[] = [];
 await page.route('**/api/lead/personality', async route => {
  if (route.request().method() === 'POST') {
   mode = route.request().postDataJSON().mode;
   saved.push(mode);
  }
  await route.fulfill({json:{api:API, mode}});
 });
 async function open() {
  await searchBox(page).fill('Lead personality');
  await result(page, 'Lead personality').click();
 }
 try {
  await open();
  for (const [label, value] of [['Explanatory','teacher'],['Pragmatic','pragmatic'],['Essential','extreme_saver']]) {
   await page.locator(`input[type=radio][value=${value}]`).check();
   await page.waitForFunction(() => !document.querySelector('fieldset[disabled] input[name]'));
   expect(saved.at(-1)).toBe(value);
  }
  await page.reload();
  await open();
  // The radios render before the saved mode arrives, so wait for the checked one.
  await page.locator('input[type=radio][value=extreme_saver]:checked').waitFor();
 } finally { await page.close(); }
});

test('changing the Agy limit saves only that runner and disabling preserves the selection', async () => {
 const page=await browser.newPage();
 const changes:unknown[]=[];
 const settings={api:API,window:500000,claude:true,codex:true,agy:true,windows:{agy:500000,claude:500000,codex:500000}};
 try {
  await page.route('**/api/runners/auto-compact**',async route=>{
   if(route.request().method()==='POST'){
    const body=route.request().postDataJSON();
    changes.push([new URL(route.request().url()).pathname,body]);
    settings.agy=body.enabled;
    settings.windows.agy=body.window??settings.windows.agy;
   }
   await route.fulfill({json:settings});
  });
  await page.goto(server.url+'?compact');
  const limit=page.getByRole('combobox',{name:/Antigravity/});
  await limit.selectOption('250000');
  await page.locator('select:enabled:has(option:checked[value="250000"])').waitFor();
  await page.getByRole('checkbox').click();
  await page.locator('input:enabled:not(:checked)').waitFor();
  expect(await limit.isDisabled()).toBe(true);
  expect(await limit.inputValue()).toBe('250000');
  expect(changes).toEqual([
   ['/api/runners/auto-compact/agy',{api:API,enabled:true,window:250000}],
   ['/api/runners/auto-compact/agy',{api:API,enabled:false}],
  ]);
 } finally {await page.close();}
});

async function profilePage(saved:object={}){
 const page=await browser.newPage();
 page.setDefaultTimeout(2000);
 const models=['one','two'].map(modelId=>({modelId,label:modelId,thinkingLevels:['high']}));
 await page.route('**/api/models*',route=>route.fulfill({json:{runners:[{runnerId:'codex',label:'Codex',available:true,models}]}}));
 await page.route('**/api/forge/settings*',route=>route.fulfill({json:{status:'ok',data:route.request().method()==='GET'
  ?{enabled:false,revision:0,repository:'team/demo',label:'approved',target:'main',leadLimit:3,...saved}
  :{viewerLogin:'signed-in',target:'main',labels:[{id:'1',name:'approved'}]}}}));
 return page;
}

test('Forge requires a saved profile and shares profiles both ways without a reload', async()=>{
 const page=await profilePage();
 try{
  await page.goto(server.url+'?profiles');
  const forge=page.locator('.forge-settings');
  const toggle=forge.getByRole('switch');
  await forge.getByText('@signed-in',{exact:false}).waitFor();
  await forge.getByLabel('Approval label').locator('option:not([disabled])').filter({hasText:'approved'}).waitFor({state:'attached'});
  expect(await toggle.isDisabled()).toBe(true);
  await forge.getByRole('button',{name:'New profile'}).click();
  await forge.getByLabel('Profile name').fill('First');
  await forge.getByLabel('Model for quality',{exact:true}).selectOption('two');
  await forge.getByRole('button',{name:'Save profile'}).click();
  expect(await toggle.isEnabled()).toBe(true);
  await page.getByRole('button',{name:'Assignments',exact:true}).click();
  const dialog=page.getByRole('dialog');
  await dialog.getByLabel('Saved profile').selectOption('First');
  expect(await dialog.getByLabel('Model for quality',{exact:true}).inputValue()).toBe('two');
  await dialog.getByLabel('Model for Lead',{exact:true}).selectOption('two');
  await dialog.getByLabel('Profile name').fill('Second');
  await dialog.getByRole('button',{name:'Save profile'}).click();
  await page.keyboard.press('Escape');
  const picker=forge.getByLabel('Work profile');
  expect(await picker.inputValue()).toBe('');
  await picker.selectOption('Second');
  expect(await picker.inputValue()).toBe('Second');
 }finally{await page.close();}
});

test('Forge preselects the only profile and preserves an unmatched host team', async()=>{
 for(const existing of [false,true]){
  const lead={runnerId:'codex',modelId:'one'};
  const page=await profilePage(existing?{enabled:true,members:{lead:{...lead,modelId:'two'}}}:{});
  try{
   await page.addInitScript(assignment=>localStorage.setItem('deck2.session.assignment-profiles',
    JSON.stringify([{name:'Only',members:{lead:assignment}}])),lead);
   await page.goto(server.url+'?profiles');
   const forge=page.locator('.forge-settings');
   expect(await forge.getByLabel('Work profile').inputValue()).toBe(existing?'':'Only');
   expect(await forge.getByRole('switch').getAttribute('aria-checked')).toBe(String(existing));
   if(existing)expect(await forge.getByText(/lead .*codex .*two/i).count()).toBe(1);
  }finally{await page.close();}
 }
});

test('Forge status refresh leaves the settings draft and previous session usable',async()=>{
 const page=await profilePage({enabled:true});
 const release=Promise.withResolvers<void>();
 let reads=0;
 await page.route('**/api/forge/status*',async route=>{
  const request=route.request();
  expect(request.method()).toBe('GET');
  expect(new URL(request.url()).searchParams.get('projectId')).toBe('demo');
  if(++reads===1){
   await route.fulfill({json:{status:'ok',page:{items:[{workId:'w',state:'working',title:'Fix parser',sessionId:'s1'}]}}});
  }else{
   await release.promise;
   await route.fulfill({json:{status:'crashed'}});
  }
 });
 try{
  await page.goto(server.url+'?profiles');
  const panel=page.locator('.forge-settings');
  const session=panel.getByRole('link',{name:/session/i});
  await session.waitFor();
  await panel.getByRole('button',{name:/refresh activity/i}).click();
  const draft=panel.getByLabel('Coordinator instructions');
  await draft.fill('Keep my changes');
  expect(await session.getAttribute('href')).toBe('?session=s1');
  release.resolve();
  await panel.getByText(/out of date/i).waitFor();
  expect(await session.isVisible()).toBe(true);
  expect(await draft.inputValue()).toBe('Keep my changes');
  expect(reads).toBe(2);
 }finally{release.resolve();await page.close();}
});

test('Forge prioritizes decisions, keeps history keyboard accessible and recovers from busy reads',async()=>{
 const page=await profilePage({enabled:true});
 const states=['closed','queued','working','ready','waiting_user','merged','attention'];
 const items=states.map(state=>({workId:state,state,title:'Item '+state}));
 let reads=0;
 await page.route('**/api/forge/status*',route=>{
  const work=new URL(route.request().url()).searchParams.get('workId');
  const json=work?{status:'ok',page:{}}:++reads===2?{status:'ok',page:{items}}:{status:'busy'};
  return route.fulfill({json});
 });
 try{
  await page.goto(server.url+'?profiles');
  const panel=page.getByRole('region',{name:'Forge activity'});
  await panel.getByText('Item attention').waitFor();
  expect(await panel.locator('li strong').allTextContents()).toEqual([
   'Item waiting_user','Item attention','Item ready','Item working','Item queued',
  ]);
  const history=panel.locator('summary');
  expect(await history.textContent()).toContain('2');
  await history.press('Enter');
  await panel.getByText('Item merged').waitFor();
  await history.press('Space');
  await panel.getByText('Item merged').waitFor({state:'hidden'});
  expect(reads).toBe(2);
  await panel.getByRole('button',{name:/refresh/i}).click();
  await panel.getByText(/busy/i).waitFor();
  expect(reads).toBeGreaterThan(3);
  expect(reads).toBeLessThanOrEqual(5);
  expect(await panel.getByText('Item attention').isVisible()).toBe(true);
 }finally{await page.close();}
});

import {afterAll,afterEach,beforeAll,beforeEach,expect,test} from 'bun:test';
import {chromium,type Browser,type Page} from 'playwright';

let browser:Browser;
let page:Page;
let script:string;
const url='http://deck.test/';
const lifecycle={timeout:15000};
beforeAll(async()=>{
 const entry=import.meta.dir+'/terminal-fixture.tsx';
 const fixture=await Bun.build({
  entrypoints:[entry],
  files:{[entry]:`
   import {createRoot} from 'react-dom/client';
   import {TerminalSettings} from './terminal-settings';
   createRoot(document.getElementById('root')).render(<TerminalSettings/>);
  `},
  target:'browser',
 });
 if(!fixture.success)throw new AggregateError(fixture.logs,'Terminal fixture build failed');
 script=await fixture.outputs[0].text();
 browser=await chromium.launch({executablePath:process.env.DECK2_CHROMIUM});
},lifecycle);
afterAll(async()=>{await browser?.close();},lifecycle);
beforeEach(async()=>{
 page=await browser.newPage();
 page.setDefaultTimeout(1500);
 await page.route(url,route=>route.fulfill({contentType:'text/html',body:'<div id="root"></div>'}));
 await page.goto(url);
},lifecycle);
afterEach(async()=>{await page?.close();},lifecycle);

async function openSettings(status:number,code:string,saveStatus=200,problem?:{code:string,message:string}){
 const writes:unknown[]=[];
 await page.route(url+'api/terminals/config',route=>{
  const request=route.request();
  if(request.method()==='GET')return status?route.fulfill({status,json:{code}}):route.abort();
  const body=request.postDataJSON();
  writes.push(body);
  if(saveStatus===409&&!body.force)return route.fulfill({status:409,json:{code:'terminals_busy',busyTerminals:1}});
  if(problem)return route.fulfill({status:saveStatus,json:problem});
  return route.fulfill({status:body.force?200:saveStatus,json:body});
 });
 await page.addScriptTag({content:script});
 await page.getByRole('status').filter({hasNotText:/checking/i}).or(page.getByText(/on the Deck host/)).first().waitFor();
 expect(writes).toEqual([]);
 expect(await page.getByRole('checkbox').isDisabled()).toBe(true);
 return writes;
}

test('local repair saves off before allowing a separate opt-in',async()=>{
 const writes=await openSettings(503,'terminal-config');
 await page.getByRole('button',{name:/replace.*off/i}).click();
 const toggle=page.getByRole('checkbox');
 await page.getByRole('button').waitFor({state:'detached'});
 expect(writes).toEqual([{enabled:false}]);
 expect(await toggle.isChecked()).toBe(false);
 await toggle.click();
 await page.getByRole('checkbox',{checked:true}).waitFor();
 expect(writes).toEqual([{enabled:false},{enabled:true}]);
});

for(const problem of [
 {code:'terminal-config',message:'Preference write failed'},
 {code:'host-unavailable',message:'Host suspended during repair 731'},
]){
 test('failed repair allows retry and reports '+problem.code,async()=>{
  const writes=await openSettings(503,'terminal-config',503,problem);
  await page.getByRole('button').click();
  const message=await page.getByRole('alert').innerText();
  if(problem.code==='terminal-config')expect(message).toContain('terminal-config.json');
  else expect(message).toContain(problem.message);
  expect(await page.getByRole('button').isEnabled()).toBe(true);
  expect(writes).toEqual([{enabled:false}]);
  expect(await page.getByRole('checkbox').isDisabled()).toBe(true);
 });
}

test('repair requires confirmation before forcing busy shells closed',async()=>{
 const writes=await openSettings(503,'terminal-config',409);
 page.once('dialog',dialog=>dialog.dismiss());
 await page.getByRole('button').click();
 await page.getByRole('button',{disabled:false}).waitFor();
 expect(writes).toEqual([{enabled:false}]);
 page.once('dialog',dialog=>dialog.accept());
 await page.getByRole('button').click();
 await page.getByRole('checkbox',{disabled:false}).waitFor();
 expect(writes).toEqual([{enabled:false},{enabled:false},{enabled:false,force:true}]);
});

for(const [status,code] of [[403,'terminal-config-local'],[503,'other'],[500,'terminal-config'],[0,'network']] as const){
 test('no repair for '+status+' '+code,async()=>{
  await openSettings(status,code);
  expect(await page.getByRole('button').count()).toBe(0);
 });
}

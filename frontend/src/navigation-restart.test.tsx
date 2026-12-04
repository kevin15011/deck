import {afterAll, beforeAll, expect, test} from 'bun:test';
import {chromium, type Browser} from 'playwright';

let browser:Browser;
let server:ReturnType<typeof Bun.serve>;

beforeAll(async()=>{
 const fixture=await Bun.build({
  entrypoints:['./navigation-restart-fixture.tsx'],
  files:{'./navigation-restart-fixture.tsx':`
   import {createRoot} from 'react-dom/client';
   import {useOriginalHistory} from './frontend/src/history';
   import {ApplicationSettings} from './frontend/src/application-settings';
   localStorage.setItem('deck2.original-history-selection.source',JSON.stringify({project:'project',session:'Historical A'}));
   function History(){
    const history=useOriginalHistory(true,()=>{});
    return <><button onClick={()=>history.select(undefined)}>Live B</button>
     <output>{history.selection?.session??'Live conversation'}</output><output>{history.source}</output></>;
   }
   createRoot(document.getElementById('root')).render(location.pathname==='/history'?<History/>:<ApplicationSettings/>);
  `},
  target:'browser',
 });
 const script=await fixture.outputs[0].text();
 server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(request){
  return new URL(request.url).pathname==='/fixture.js'
   ?new Response(script,{headers:{'Content-Type':'text/javascript'}})
   :new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>',{headers:{'Content-Type':'text/html'}});
 }});
 browser=await chromium.launch({executablePath:process.env.DECK2_CHROMIUM});
});
afterAll(async()=>{await browser?.close();await server?.stop(true);});

test('late history hydration does not replace a live navigation',async()=>{
 const page=await browser.newPage();
 try{
  const response=Promise.withResolvers<void>();
  const requested=Promise.withResolvers<void>();
  await page.route('**/api/history/projects',async route=>{
   requested.resolve();
   await response.promise;
   await route.fulfill({json:{source:'source',projects:[{projectId:'project'}],issues:[]}});
  });
  await page.route('**/api/history/projects/*/sessions?*',route=>route.fulfill({json:{sessions:[]}}));
  await page.goto(new URL('/history',server.url).href);
  await requested.promise;
  await page.getByRole('button',{name:'Live B'}).click();
  response.resolve();
  await page.getByText('source',{exact:true}).waitFor();
  expect(await page.getByText('Live conversation',{exact:true}).count()).toBe(1);
 }finally{await page.close();}
});

test('a stalled status poll recovers and busy work needs explicit force confirmation',async()=>{
 const page=await browser.newPage();
 try{
  const stalled=Promise.withResolvers<void>();
  let gets=0;
  const posts:unknown[]=[];
  await page.clock.install();
  await page.route('**/api/application/restart',async route=>{
   if(route.request().method()==='POST'){
    posts.push(route.request().postDataJSON());
    return route.fulfill({status:202,json:{restarting:true}});
   }
   if(++gets===1){stalled.resolve();return;}
   return route.fulfill({json:{generation:'boot',available:true,busy:true,busySessions:2,busyTerminals:1}});
  });
  await page.goto(server.url.href);
  await stalled.promise;
  await page.clock.runFor(7000);
  const force=page.getByRole('button',{name:'Force restart',exact:true});
  await force.waitFor({timeout:1000});
  expect(await force.isEnabled()).toBe(true);
  await force.click();
  const dialog=page.getByRole('dialog');
  await dialog.getByText(/2 conversations/).waitFor({timeout:1000});
  expect(posts).toEqual([]);
  await dialog.getByRole('button',{name:'Cancel'}).click();
  expect(posts).toEqual([]);
  await force.click();
  const sent=page.waitForResponse(r=>r.request().method()==='POST'&&r.url().endsWith('/api/application/restart'));
  await dialog.getByRole('button',{name:'Force restart'}).click();
  await sent;
  expect(posts).toEqual([{api:7,generation:'boot',force:true}]);
 }finally{await page.close();}
});

import {afterAll,beforeAll,expect,test} from 'bun:test';
import {chromium,type Browser} from 'playwright';
import type {Phase,SteeringReceipt} from './api';

let browser:Browser;
let script:string;
beforeAll(async()=>{
 const bundle=await Bun.build({entrypoints:['./frontend/src/live-steering.fixture.tsx'],target:'browser'});
 script=await bundle.outputs[0].text();
 browser=await chromium.launch({executablePath:process.env.DECK2_CHROMIUM});
},20000);
afterAll(()=>browser?.close());

async function setup(){
 const page=await browser.newPage();
 const posts:string[]=[];
 await page.route('http://localhost/**',route=>{
  if(route.request().method()==='POST'){
   posts.push(new URL(route.request().url()).pathname);
   return route.fulfill({json:{id:'live',resendRequested:true}});
  }
  return route.fulfill({contentType:'text/html',body:'<body></body>'});
 });

 await page.goto('http://localhost/');
 const command={session:'s',threadId:'t',expectedTurnId:'turn',id:'live',queuedSource:{id:'q',attempt:'a'}};
 await page.evaluate(command=>localStorage.setItem('deck2.queued-steering.s',JSON.stringify({root:'root',command})),command);
 await page.addScriptTag({content:script});
 async function show(state:SteeringReceipt['state'],phase:Phase='running',owner='s',changes:Partial<SteeringReceipt>={},root='root'){
  const receipt={text:'',prompt:'test',detail:'',attachments:[],decisions:[],leadImages:[],accepted_ms:1,session:owner,id:root,thread:'t',turn:'turn',phase,steering:[{...command,text:'message',admittedMs:1,state,...changes}]};
  await page.evaluate(args=>(window as any).show(...args),[owner,receipt]);
  return page.locator('output').innerText();
 }
 return {show,posts,page};
}

test('late acceptance clears only the matching live delivery',async()=>{
 const {show,posts}=await setup();
 expect(await show('uncertain')).toBeTruthy();
 expect(await show('accepted','running','s',{queuedSource:{id:'q',attempt:'other'}})).toBeTruthy();
 expect(await show('uncertain','running','s',{},'other-root')).toBe('');
 expect(await show('accepted')).toBe('');
 expect(posts).toEqual([]);
},20000);

test('waiting becomes unknown with duplicate warning until explicit resend',async()=>{
 const {show,posts,page}=await setup();
 for(const state of ['pending','dispatching','uncertain'] as const)
  expect(await show(state)).toMatch(/waiting.*confirmation/i);
 const unknown=await show('uncertain','completed');
 expect(unknown).toMatch(/unknown/i);
 expect(unknown).toMatch(/already.*duplicate.*check.*conversation/i);
 expect(await show('uncertain','completed','other')).toBe('');
 expect(await show('uncertain','completed')).toBe(unknown);
 expect(posts).toEqual([]);
 const resend=page.getByRole('button',{name:'Resend message'});
 expect(await page.locator('.user-message').getByText(unknown).isVisible()).toBe(true);
 const response=page.waitForResponse('**/resend');
 await resend.click({timeout:1500});
 await response;
 expect(posts).toEqual(['/api/commands/root/steering/live/resend']);
 expect(await show('uncertain','completed','s',{resendRequested:true})).toBe('');
 expect(await resend.count()).toBe(0);
},20000);

test('rejection reports queue return only in its own session',async()=>{
 const {show,posts}=await setup();
 await show('uncertain');
 expect(await show('rejected')).toMatch(/returned.*queue/i);
 expect(await show('rejected','running','other')).toBe('');
 expect(posts).toEqual([]);
},20000);

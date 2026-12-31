import {afterAll, afterEach, beforeAll, beforeEach, expect, test} from 'bun:test';
import {chromium, type Browser, type Page} from 'playwright';

let browser: Browser;
let page: Page;
let script: string;

beforeAll(async () => {
 const fixture = await Bun.build({
  entrypoints: ['./branch-fixture.tsx'],
  files: {'./branch-fixture.tsx': `
   import React from 'react';
   import {createRoot} from 'react-dom/client';
   import {flushSync} from 'react-dom';
   import {SessionBranch} from './frontend/src/session-branch';
   const root = createRoot(document.querySelector('main'));
   const timers = new Map();
   window.setInterval = (fn, ms) => { timers.set(fn, ms); return fn; };
   window.clearInterval = id => timers.delete(id);
   window.tick = () => timers.forEach((ms, fn) => { if(ms === 5000) fn(); });
   window.visibility = state => {
    Object.defineProperty(document, 'visibilityState', {configurable:true, value:state});
    document.dispatchEvent(new Event('visibilitychange'));
   };
   window.calls = [];
   // Ignore abort deliberately so late responses exercise the generation check.
   window.fetch = (url, {signal}) => new Promise(resolve => calls.push({url, signal, resolve}));
   window.selectSession = (session, working=false) =>
    flushSync(() => root.render(<SessionBranch session={session} working={working}/>));
   selectSession('a');
  `},
  target: 'browser',
 });
 script = await fixture.outputs[0].text();
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});
afterAll(async () => {await browser?.close();});
beforeEach(async () => {
 page = await browser.newPage();
 await page.setContent('<main></main><textarea></textarea>');
 await page.addScriptTag({content:script,type:'module'});
 await page.waitForFunction('window.calls?.length === 1');
 expect(await page.evaluate<string>('calls[0].url')).toBe('/api/sessions/a/git-identity');
});
afterEach(async () => {await page.close();});

async function reply(index:number, body:object, status=200) {
 await page.evaluate(({index,body,status}) => {
  (window as any).calls[index].resolve(Response.json(body,{status}));
  return new Promise<void>(done => requestAnimationFrame(() => requestAnimationFrame(() => done())));
 }, {index,body,status});
 return page.locator('main').textContent();
}

test('focused polling picks up external changes without interrupting typing', async () => {
 expect(await reply(0,{currentBranch:'main'})).toBe('main');
 await page.locator('textarea').focus();
 await page.keyboard.type('a');
 expect(await page.evaluate<number>('tick(); calls.length')).toBe(2);
 expect(await reply(1,{currentBranch:'feature'})).toBe('feature');
 await page.keyboard.type('b');
 expect(await page.locator('textarea').inputValue()).toBe('ab');
});

test('hidden tabs stop polling and visibility and focus refresh immediately', async () => {
 await reply(0,{});
 expect(await page.evaluate<number>("visibility('hidden'); tick(); calls.length")).toBe(1);
 expect(await page.evaluate<number>("visibility('visible'); calls.length")).toBe(2);
 await reply(1,{});
 expect(await page.evaluate<number>("window.dispatchEvent(new Event('focus')); calls.length")).toBe(3);
});

test('a session switch aborts the old request and ignores its late response', async () => {
 await page.evaluate("selectSession('b')");
 expect(await page.evaluate<boolean>('calls[0].signal.aborted')).toBe(true);
 expect(await page.evaluate<string>('calls[1].url')).toBe('/api/sessions/b/git-identity');
 expect(await reply(1,{currentBranch:'new'})).toBe('new');
 expect(await reply(0,{currentBranch:'stale'})).toBe('new');
});

test('ticks do not stack requests while focus and activity changes supersede stale reads', async () => {
 expect(await page.evaluate<number>('tick(); tick(); calls.length')).toBe(1);
 expect(await page.evaluate<number>("window.dispatchEvent(new Event('focus')); calls.length")).toBe(2);
 expect(await page.evaluate<boolean>('calls[0].signal.aborted')).toBe(true);
 expect(await reply(1,{currentBranch:'focused-branch'})).toBe('focused-branch');
 expect(await reply(0,{currentBranch:'stale-branch'})).toBe('focused-branch');
 expect(await page.evaluate<number>("selectSession('a',true); calls.length")).toBe(3);
});

test('busy preserves the branch while detached and unavailable identities clear it', async () => {
 await reply(0,{currentBranch:'main'});
 const focus = () => page.evaluate("window.dispatchEvent(new Event('focus'))");
 await focus();
 expect(await reply(1,{},503)).toBe('main');
 await focus();
 expect(await reply(2,{currentBranch:null})).toBe('');
 await focus();
 expect(await reply(3,{currentBranch:'back'})).toBe('back');
 await focus();
 expect(await reply(4,{})).toBe('');
});

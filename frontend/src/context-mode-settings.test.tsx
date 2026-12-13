import {afterAll, afterEach, beforeAll, beforeEach, expect, test} from 'bun:test';
import {chromium, type Browser, type Page, type Route} from 'playwright';
import {API} from './api';

let browser: Browser;
let server: ReturnType<typeof Bun.serve>;
let page: Page;
const legacy = {api: API, state: 'installed', version: '2.2.14', detail: 'Package found', outcome: null};
const report = {
 ...legacy, source: 'native_plugin', plugin: 'enabled', mcp: 'unverified', hooks: 'unsupported',
 effective: 'unverified', loaded_version: null, available_version: '2.2.15', verified: false,
 desired: 'native', pending: false, diagnostic: 'Tool inventory could not be verified',
 actions: ['refresh', 'repair', 'disable', 'uninstall'],
};

beforeAll(async () => {
 const fixture = await Bun.build({
  entrypoints: ['./context-mode-settings-fixture.tsx'],
  files: {'./context-mode-settings-fixture.tsx': `
   import {createRoot} from 'react-dom/client';
   import {RtkSettings} from './frontend/src/configuration';
   createRoot(document.getElementById('root')).render(<RtkSettings w={{host_id:'host'}} connected projectId="project"/>);
  `},
  target: 'browser',
 });
 const script = await fixture.outputs[0].text();
 server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
  if (new URL(request.url).pathname === '/fixture.js') {
   return new Response(script, {headers: {'Content-Type': 'text/javascript'}});
  }
  return new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>', {
   headers: {'Content-Type': 'text/html'},
  });
 }});
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});
afterAll(async () => {
 await browser?.close();
 await server?.stop(true);
});
beforeEach(async () => {
 page = await browser.newPage();
 page.setDefaultTimeout(8000);
});
afterEach(async () => { await page?.close(); });

async function mount(handler: (route: Route) => Promise<void>) {
 await page.route('**/api/**', route => {
  if (new URL(route.request().url()).pathname.startsWith('/api/tools/context-mode')) return handler(route);
  return route.fulfill({json: {}});
 });
 await page.goto(server.url.href);
}

const card = (name: string) => page.getByRole('region', {name, exact: true});
const button = (name: string) => page.getByRole('button', {name, exact: true});

test('inspects four runners passively and Refresh adopts the POST report', async () => {
 const inspected = new Set<string>();
 const changes: unknown[] = [];
 await mount(route => {
  const req = route.request();
  const url = new URL(req.url());
  if (req.method() === 'GET') {
   inspected.add(url.pathname);
   return route.fulfill({json: report});
  }
  changes.push({path: url.pathname, project: url.searchParams.get('projectId'), body: req.postDataJSON()});
  return route.fulfill({json: {...report, pending: true, verified: true, loaded_version: '2.2.12', actions: ['refresh']}});
 });
 for (const name of ['Codex', 'Claude Code', 'OpenCode', 'Antigravity']) {
  await card(name).getByText(report.diagnostic).waitFor();
 }
 const opencode = card('OpenCode');
 expect(inspected.size).toBe(4);
 expect(changes).toEqual([]);
 expect(await opencode.getByText('Unknown', {exact: true}).isVisible()).toBe(true);
 expect(await opencode.getByText(report.available_version, {exact: true}).isVisible()).toBe(true);
 expect(await opencode.getByRole('button', {name: /^Update Context Mode/}).count()).toBe(0);
 await button('Refresh Context Mode status for OpenCode').click();
 await opencode.getByText('2.2.12', {exact: true}).waitFor();
 expect(await opencode.getByText(/pending.*adoption/i).isVisible()).toBe(true);
 expect(await opencode.getByText('Verified', {exact: true}).count()).toBe(0);
 expect(changes).toEqual([{path: '/api/tools/context-mode/runners/opencode', project: 'project', body: {api: API, action: 'refresh'}}]);
}, 20_000);

test('honors server actions and confirms removal before sending it', async () => {
 const changes: string[] = [];
 await mount(route => {
  if (route.request().method() === 'GET') return route.fulfill({json: report});
  const {action} = route.request().postDataJSON();
  changes.push(action);
  const enabled = action === 'enable';
  return route.fulfill({json: {...report, desired: enabled?'enabled':'disabled', actions: ['refresh', enabled?'disable':'enable']}});
 });
 const uninstall = button('Uninstall Context Mode for Codex');
 page.once('dialog', dialog => void dialog.dismiss());
 await uninstall.click();
 expect(changes).toEqual([]);
 page.once('dialog', dialog => void dialog.accept());
 await uninstall.click();
 const enable = button('Enable Context Mode for Codex');
 await Promise.all([
  page.waitForResponse(response => response.request().method() === 'POST' && response.request().postDataJSON().action === 'enable'),
  enable.click(),
 ]);
 await Promise.all([
  page.waitForResponse(response => response.request().method() === 'POST' && response.request().postDataJSON().action === 'disable'),
  button('Disable Context Mode for Codex').click(),
 ]);
 expect(changes).toEqual(['uninstall', 'enable', 'disable']);
}, 20_000);

test('an external Codex registration requires consent before the first repair', async () => {
 const actions: string[] = [];
 const stale = {...report, state: 'stale', actions: ['refresh', 'repair', 'disable']};
 await mount(route => {
  const req = route.request();
  if (req.method() === 'GET') return route.fulfill({json: stale});
  const {action} = req.postDataJSON();
  actions.push(action);
  return route.fulfill({json: action === 'repair' ? {...report, actions: ['refresh', 'disable']} : stale});
 });
 const repair = button('Repair Context Mode for Codex');
 await button('Refresh Context Mode status for Codex').click();
 let dismissed = false;
 page.once('dialog', dialog => {
  dismissed = true;
  void dialog.dismiss();
 });
 await repair.click();
 expect(dismissed).toBe(true);
 expect(actions).toEqual(['refresh']);
 page.once('dialog', dialog => void dialog.accept());
 await repair.click();
 await repair.waitFor({state: 'detached'});
 expect(actions).toEqual(['refresh', 'repair']);
 expect(await button('Uninstall Context Mode for Codex').count()).toBe(0);
}, 20_000);

test('keeps legacy install actions and leaves runtime evidence unknown', async () => {
 const changes: string[] = [];
 await mount(route => {
  if (route.request().method() === 'GET') {
   return route.fulfill({json: changes.includes('install')?legacy:{...legacy, state: 'not_installed', version: null}});
  }
  const {action} = route.request().postDataJSON();
  changes.push(action);
  if (action === 'refresh') return route.fulfill({status: 422, body: 'unknown variant refresh'});
  return route.fulfill({json: {...legacy, outcome: 'installed'}});
 });
 await button('Install Context Mode for Claude Code').click();
 await card('Claude Code').getByText('2.2.14', {exact: true}).waitFor();
 expect(await card('Claude Code').getByText('Unknown', {exact: true}).count()).toBeGreaterThan(0);
 await button('Refresh Context Mode status for Claude Code').click();
 await card('Claude Code').getByText(/passive status check/i).waitFor();
 expect(changes).toEqual(['install', 'refresh']);
}, 20_000);

test('blocks overlapping runner changes and re-inspects after a failed Repair', async () => {
 let finishRepair!: () => void;
 const held = new Promise<void>(resolve => { finishRepair = resolve; });
 const actions: string[] = [];
 const conflict = 'The runner configuration changed during repair';
 await mount(async route => {
  if (route.request().method() === 'GET') {
   return route.fulfill({json: actions.length ? {
    ...report, state: 'conflict', diagnostic: conflict, actions: ['refresh', 'update'],
   } : report});
  }
  const {action} = route.request().postDataJSON();
  actions.push(action);
  if (action === 'repair') {
   await held;
   return route.fulfill({status: 409, json: {code: 'tool_change_failed', message: conflict}});
  }
  return route.fulfill({json: {...report, actions: ['refresh']}});
 });
 try {
  await Promise.all([
   page.waitForRequest(req => req.method() === 'POST'),
   button('Repair Context Mode for Codex').click(),
  ]);
  expect(await button('Refresh Context Mode status for Antigravity').isDisabled()).toBe(true);
 } finally {
  finishRepair();
 }
 await card('Codex').getByRole('alert').filter({hasText: conflict}).waitFor();
 const update = button('Update Context Mode for Codex');
 await Promise.all([
  page.waitForResponse(response => response.request().method() === 'POST' && response.request().postDataJSON().action === 'update'),
  update.click(),
 ]);
 expect(actions).toEqual(['repair', 'update']);
}, 20_000);

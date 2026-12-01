import {afterAll, afterEach, beforeAll, beforeEach, expect, test} from 'bun:test';
import {chromium, type Browser, type Page, type Route} from 'playwright';

const summary = {
 generation: 'sample one', measuredAt: 1795800000000, status: 'ready',
 refreshing: false, stale: false, complete: true, remainingTables: 0, skippedLocations: 0,
 totalAllocatedBytes: 8192, canViewDetails: true, importedHistory: null,
 legacyDeck1: {allocatedBytes: 3072},
 categories: ['chats', 'attachments', 'tools', 'logs', 'databaseOverhead', 'other'].map((id, index) => ({
  id, allocatedBytes: index < 2 ? null : 1024, storedContentBytes: index < 2 ? 4096 : null,
  reusableBytes: null,
 })),
};
const details = {
 generation: summary.generation,
 paths: {state: '/deck/state', managed: '/deck/tools', legacyDeck1: [], skipped: []},
 databaseComponents: {state: {
  path: '/deck/state/deck2.sqlite', allocatedBytes: 4096, walAllocatedBytes: 1024,
  shmAllocatedBytes: 0, journalAllocatedBytes: 0, pageCount: 1, pageSize: 4096,
  reusableBytes: 0, storedContentBytes: null,
 }},
 unassignedStoredContentBytes: 0,
 topProjects: [{id: 'p', name: '/private/project', projectId: null, storedContentBytes: 4096}],
 topSessions: [{id: 's', name: 'Private session', projectId: 'p', storedContentBytes: 2048}],
 eligibleLogArchives: [{path: '/deck/state/archive.log', allocatedBytes: 2048}],
};
let browser: Browser;
let server: ReturnType<typeof Bun.serve>;
let page: Page;

beforeAll(async () => {
 const fixture = await Bun.build({
  entrypoints: ['./storage-settings-fixture.tsx'],
  files: {'./storage-settings-fixture.tsx': `
   import {createRoot} from 'react-dom/client';
   import {StorageSettings} from './frontend/src/storage-settings';
   createRoot(document.getElementById('root')).render(<StorageSettings/>);
  `},
  target: 'browser',
 });
 const script = await fixture.outputs[0].text();
 server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
  return new URL(request.url).pathname === '/fixture.js'
   ? new Response(script, {headers: {'Content-Type': 'text/javascript'}})
   : new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>', {
    headers: {'Content-Type': 'text/html'},
   });
 }});
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});
afterAll(async () => {
 await browser?.close();
 await server?.stop(true);
});
beforeEach(async () => { page = await browser.newPage({locale: 'en-US'}); });
afterEach(async () => { await page?.close(); });

async function mount(respond: (url: URL, route: Route) => Parameters<Route['fulfill']>[0] = () => undefined) {
 const requests: string[] = [];
 await page.route('**/api/storage**', async route => {
  const request = route.request();
  const url = new URL(request.url());
  requests.push(request.method() + ' ' + url.pathname + url.search);
  const response = respond(url, route);
  if (response !== undefined) return route.fulfill(response);
  return route.fulfill({json: url.pathname.endsWith('/details') ? details : summary});
 });
 await page.goto(server.url.href);
 await page.getByText('8 KiB', {exact: true}).waitFor();
 return requests;
}

const show = () => page.getByRole('button', {name: 'Show details'});
const clear = () => page.getByRole('button', {name: 'Clear old logs'});

test('shows the aggregate categories and separate legacy allocation before requesting details', async () => {
 const requests = await mount();
 for (const label of ['Chats & sessions', 'Attachments & images', 'Dictation & managed tools',
  'Logs & notifications', 'Database overhead / WAL', 'Other host data', 'Legacy Deck 1']) {
  await page.getByText(label, {exact: true}).waitFor();
 }
 expect(await page.getByText('3 KiB', {exact: true}).count()).toBe(1);
 expect(await page.getByRole('heading', {name: 'Top sessions'}).count()).toBe(0);
 expect(requests).toEqual(['GET /api/storage']);
});

test('loads details for the displayed generation and removes them when collapsed', async () => {
 const requests = await mount();
 await show().click();
 await page.getByText('/private/project', {exact: true}).waitFor();
 await page.getByText('Private session', {exact: true}).waitFor();
 await page.getByText('/deck/state/deck2.sqlite', {exact: true}).waitFor();
 await clear().waitFor();
 expect(requests).toContain('GET /api/storage/details?generation=sample%20one');
 await page.getByRole('button', {name: 'Hide details'}).click();
 expect(await page.getByText('Private session', {exact: true}).count()).toBe(0);
});

test('posts the reviewed generation and reloads storage after reporting released bytes', async () => {
 let cleared = false;
 let payload: unknown;
 const requests = await mount((url, route) => {
  if (url.pathname.endsWith('/clear-old-logs')) {
   payload = route.request().postDataJSON();
   cleared = true;
   return {json: {releasedBytes: 2048, deletedCount: 1, skippedCount: 0}};
  }
  if (cleared && url.pathname === '/api/storage') return {json: {...summary, generation: 'new'}};
  if (cleared) return {json: {...details, generation: 'new', eligibleLogArchives: []}};
 });
 await show().click();
 await clear().click();
 await page.getByRole('status').filter({hasText: '2 KiB released'}).waitFor();
 await page.getByText('Private session', {exact: true}).waitFor();
 expect(payload).toEqual({generation: summary.generation});
 expect(requests).toContain('POST /api/storage/clear-old-logs');
 expect(requests).toContain('GET /api/storage/details?generation=new');
 expect(await clear().count()).toBe(0);
});

test('paired devices receive summary without management buttons or local details', async () => {
 const requests = await mount(() => ({json: {...summary, canViewDetails: false}}));
 expect(await show().count()).toBe(0);
 expect(await clear().count()).toBe(0);
 expect(await page.getByRole('button', {name: 'Refresh'}).count()).toBe(0);
 expect(await page.getByText('Private session').count()).toBe(0);
 expect(requests).toEqual(['GET /api/storage']);
});

test('a stale cleanup loads the new generation and waits for another user action', async () => {
 let stale = false;
 const requests = await mount(url => {
  if (url.pathname.endsWith('/clear-old-logs')) {
   stale = true;
   return {status: 409, json: {code: 'storage-stale', message: 'Storage measurements changed.'}};
  }
  if (stale && url.pathname === '/api/storage') return {json: {...summary, generation: 'updated'}};
  if (stale) return {json: {...details, generation: 'updated', topSessions: [
   {...details.topSessions[0], name: 'Updated session'},
  ]}};
 });
 await show().click();
 await clear().click();
 await page.getByRole('status').filter({hasText: /measurements changed/i}).waitFor();
 await page.getByText('Updated session', {exact: true}).waitFor();
 expect(requests).toContain('GET /api/storage/details?generation=updated');
 expect(requests.filter(request => request.startsWith('POST'))).toEqual(['POST /api/storage/clear-old-logs']);
});

test('refreshes on request and polls an indexing measurement until ready', async () => {
 let status = 'ready';
 let refreshes = 0;
 await page.clock.install();
 const requests = await mount((url, route) => {
  if (url.pathname.endsWith('/refresh')) {
   expect(route.request().method()).toBe('POST');
   expect(route.request().postData()).toBeNull();
   refreshes++;
   status = 'indexing';
   return {status: 202, json: {jobId: 'job', status: 'refreshing', generation: summary.generation}};
  }
  return {json: {...summary, status, refreshing: status === 'indexing',
   totalAllocatedBytes: status === 'indexing' ? 8192 : refreshes > 0 ? 16384 : 8192}};
 });
 await page.getByRole('button', {name: 'Refresh'}).click();
 await page.getByRole('status').filter({hasText: 'Indexing'}).waitFor();
 status = 'ready';
 await page.clock.fastForward(1500);
 await page.getByText('16 KiB', {exact: true}).waitFor();
 const settled = requests.slice();
 await page.clock.fastForward(3000);
 expect(requests).toEqual(settled);
});

test('a stale details request loads the replacement generation', async () => {
 let stale = false;
 const requests = await mount(url => {
  if (url.pathname === '/api/storage') {
   return {json: stale ? {...summary, generation: 'current'} : summary};
  }
  if (!stale) {
   stale = true;
   return {status: 409, json: {code: 'storage-stale', message: 'Storage measurements changed.'}};
  }
  return {json: {...details, generation: 'current'}};
 });
 await show().click();
 await page.getByText('Private session', {exact: true}).waitFor();
 expect(requests).toContain('GET /api/storage/details?generation=current');
});

test('a forbidden details response withdraws storage management controls', async () => {
 await mount(url => url.pathname.endsWith('/details')
  ? {status: 403, json: {code: 'storage-local-required', message: 'Open Deck on this computer to manage storage'}}
  : undefined);
 await show().click();
 await page.getByRole('status').filter({hasText: 'Open Deck on this computer'}).waitFor();
 expect(await show().count()).toBe(0);
 expect(await clear().count()).toBe(0);
 expect(await page.getByRole('button', {name: 'Refresh'}).count()).toBe(0);
 expect(await page.getByText('/deck/state', {exact: true}).count()).toBe(0);
});

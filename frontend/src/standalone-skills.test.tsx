import {afterAll, beforeAll, expect, test} from 'bun:test';
import {chromium, type Browser} from 'playwright';

let browser: Browser;
let server: ReturnType<typeof Bun.serve>;

beforeAll(async () => {
 const bundle = await Bun.build({
  entrypoints: ['./standalone-skills-fixture.tsx'],
  files: {'./standalone-skills-fixture.tsx': `
   import {useState} from 'react';
   import {createRoot} from 'react-dom/client';
   import {StandaloneSkills} from './frontend/src/standalone-skills';
   function Fixture() {
    const [open, setOpen] = useState(true);
    return <><button onClick={() => setOpen(!open)}>Toggle settings</button>
     {open && <StandaloneSkills hostId="fixture" connected/>}</>;
   }
   createRoot(document.getElementById('root')).render(<Fixture/>);
  `},
  target: 'browser',
 });
 const script = await bundle.outputs[0].text();
 server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
  return new URL(request.url).pathname === '/fixture.js'
   ? new Response(script, {headers: {'Content-Type': 'text/javascript'}})
   : new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>', {headers: {'Content-Type': 'text/html'}});
 }});
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});

afterAll(async () => {
 await browser?.close();
 await server?.stop(true);
});

test('filters host skills, sends bulk and individual operations, and recovers the last result', async () => {
 const page = await browser.newPage();
 page.setDefaultTimeout(5000);
 const destinations = ['shared', 'claude', 'agy'].map(id => ({
  id, label: id, path: '/skills/' + id, affectedRunners: [],
 }));
 const legacyRoots = ['/home/deck/.agents/skills', '/home/deck/.config/opencode/skills', '/home/deck/.pi/agent/skills'];
 const renderer = {
  id: 'renderer', name: 'Renderer', description: 'Renders charts', category: 'Data',
  destinations: ['shared', 'claude'],
  observations: [
   ...legacyRoots.map(root => ({destinationId: 'shared', path: root + '/renderer', state: 'installed_by_deck1'})),
   {destinationId: 'shared', path: '/skills/shared/renderer', state: 'installed_by_deck'},
   {destinationId: 'claude', path: '/skills/claude/renderer', state: 'available'},
  ],
 };
 const writer = {...renderer, id: 'writer', name: 'Writer', description: 'Drafts guides', category: 'Writing', observations: []};
 const requests: {action: string; skillIds: string[] | 'all'; expectedCatalogRevision: string}[] = [];
 let operation: unknown;
 await page.route('**/api/skills**', async route => {
  const url = new URL(route.request().url());
  if (url.pathname === '/api/skills') return route.fulfill({json: {
   catalogRevision: 'revision', destinations, skills: [renderer, writer],
  }});
  if (route.request().method() === 'GET') return route.fulfill({json: operation});
  const body = route.request().postDataJSON();
  requests.push(body);
  operation = {id: 'stored-operation', action: body.action, catalogRevision: 'revision', completed: true,
   results: ['installed', 'removed', 'skipped', 'preserved', 'error'].map(outcome => ({
    skillId: 'renderer', destinationId: 'shared', path: '/skills/shared/renderer', outcome,
    state: 'installed_by_deck1', message: null,
   })),
  };
  return route.fulfill({json: operation});
 });
 try {
  await page.goto(server.url.href);
  const chips = page.getByRole('list', {name: 'Renderer destinations'}).getByRole('listitem');
  await chips.first().waitFor();
  const labels = await chips.allTextContents();
  expect(new Set(labels.slice(0, legacyRoots.length)).size).toBe(legacyRoots.length);
  for (const [index, root] of legacyRoots.entries()) {
   expect(labels[index]).toContain(root);
   expect(labels[index]).toContain('Deck 1');
   expect(await chips.nth(index).getAttribute('title')).toBe(root + '/renderer');
  }
  expect(labels[legacyRoots.length]).toContain('/skills/shared Installed');
  expect(labels.at(-1)).toBe('Claude Code Available');
  await page.getByText('/skills/agy', {exact: true}).waitFor();
  const search = page.getByRole('searchbox');
  await search.fill('guides');
  await page.getByRole('heading', {name: 'Writer'}).waitFor();
  expect(await page.getByRole('heading', {name: 'Renderer'}).count()).toBe(0);
  for (const [action, skillIds, label] of [
   ['install', 'all', 'Install all'],
   ['uninstall', 'all', 'Uninstall installed'],
   ['install', ['renderer'], 'Install Renderer'],
   ['uninstall', ['renderer'], 'Uninstall Renderer'],
  ] as const) {
   if (Array.isArray(skillIds)) await search.clear();
   const refreshed = page.waitForResponse(response => response.url().endsWith('/api/skills') && response.ok());
   await page.getByRole('button', {name: label, exact: true}).click();
   await refreshed;
   expect(requests.at(-1)).toMatchObject({action, skillIds, expectedCatalogRevision: 'revision'});
  }
  const toggle = page.getByRole('button', {name: 'Toggle settings'});
  await toggle.click();
  const recovered = page.waitForResponse(response => response.url().endsWith('/operations/stored-operation'));
  await toggle.click();
  await recovered;
  await page.getByRole('status').filter({hasText: /1 installed.*1 removed.*1 preserved.*1 skipped.*1 error/}).waitFor();
  expect(requests).toHaveLength(4);
 } finally {
  await page.close();
 }
}, 15000);
